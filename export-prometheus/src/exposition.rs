// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Zero-copy Prometheus text exposition engine.
//!
//! Stores families, samples, and labels in pre-sized flat arenas, validates Prometheus exposition
//! invariants, and renders in two passes (count then fill) into an exact-sized `SecureVec`.
use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::ops::Range;

use busbar_plugin_sdk::typed::export::{FamilyKind, Role};
use busbar_plugin_sdk::typed::{failed::F_LIMIT, refused::R_INVALID, Fail, SecureVec};

use crate::encoding::{identifier, number, text, HELP, LABEL};

const TOO_LARGE: &str = "the rendered snapshot exceeds the export answer limit";
const EMPTY_NAME: &str = "a metric family has an empty name";
const EMPTY_KEY: &str = "a metric label has an empty key";
const KIND_CLASH: &str = "metric families of different kinds share one name";
const SUFFIX_CLASH: &str = "a metric family name is reserved by a distribution";
const ROLE_OUTSIDE_KIND: &str = "a metric sample has a role its family's kind does not hold";
const RESERVED_LABEL: &str = "a metric sample carries the label its family's kind writes itself";
const DUPLICATE_LABEL: &str = "a metric sample has two labels of one name";
const DUPLICATE_SERIES: &str = "two metric samples share one name and label set";
const BAD_BUCKETS: &str =
    "a histogram's buckets are not ascending, cumulative and closed by +Inf holding its count";
const BAD_QUANTILES: &str = "a summary's quantiles are not ascending between 0 and 1";
const BAD_SUMMARY_COUNT: &str = "a summary's count must be a non-negative integer";

fn invalid(why: &'static str) -> Fail {
    Fail::refused_because(R_INVALID, why)
}

/// The failure of a rendering over the plugin's own limit or the host's.
pub(crate) fn too_large() -> Fail {
    Fail::failed_because(F_LIMIT, TOO_LARGE)
}

/// Direct-mapped cache size for repeated formatted bound values (must be power of two > 1).
const BOUNDS: usize = 32;

fn bound_slot(bits: u64) -> usize {
    const _: () = assert!(BOUNDS > 1 && BOUNDS.is_power_of_two());
    // Rotate IEEE-754 exponent and high mantissa bits into the low bits before mixing.
    let mixed = bits.rotate_left(16).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (mixed >> (u64::BITS - BOUNDS.ilog2())) as usize
}

#[derive(Clone, Copy)]
enum Text<'a> {
    Lent(&'a [u8]),
    Held(usize, usize),
}

struct Family<'a> {
    kind: FamilyKind,
    name: Text<'a>,
    help: Option<Text<'a>>,
    samples: Range<usize>,
}

struct Sample {
    role: Role,
    labels: Range<usize>,
    value: Range<usize>,
    number: f64,
    bound: f64,
}

const fn spelling(role: Role) -> (&'static str, Option<&'static str>) {
    match role {
        Role::Bucket => ("_bucket", Some("le")),
        Role::Quantile => ("", Some("quantile")),
        Role::Sum => ("_sum", None),
        Role::Count => ("_count", None),
        Role::Value | Role::Unknown => ("", None),
    }
}

fn holds(kind: FamilyKind, role: Role) -> bool {
    match kind {
        FamilyKind::Histogram => matches!(role, Role::Bucket | Role::Sum | Role::Count),
        FamilyKind::Summary => matches!(role, Role::Quantile | Role::Sum | Role::Count),
        _ => role == Role::Value,
    }
}

fn once(seen: bool) -> Result<(), Fail> {
    if seen {
        Err(invalid(DUPLICATE_SERIES))
    } else {
        Ok(())
    }
}

fn ascending(last: Option<f64>, next: f64, bad: &'static str) -> Result<(), Fail> {
    match last {
        Some(last) if next == last => Err(invalid(DUPLICATE_SERIES)),
        Some(last) if next < last => Err(invalid(bad)),
        _ => Ok(()),
    }
}

#[derive(Default)]
struct Series {
    value: bool,
    sum: bool,
    count: Option<f64>,
    bucket: Option<(f64, f64)>,
    quantile: Option<f64>,
}

impl Series {
    fn add(&mut self, family_kind: FamilyKind, sample: &Sample) -> Result<(), Fail> {
        let (value, bound) = (sample.number, sample.bound);
        match sample.role {
            Role::Bucket if bound.is_nan() || !value.is_finite() || value < 0.0 => {
                Err(invalid(BAD_BUCKETS))
            }
            Role::Bucket if self.bucket.is_some_and(|(_, below)| value < below) => {
                Err(invalid(BAD_BUCKETS))
            }
            Role::Bucket => {
                ascending(self.bucket.map(|(last, _)| last), bound, BAD_BUCKETS)?;
                self.bucket = Some((bound, value));
                Ok(())
            }
            Role::Quantile if !(0.0..=1.0).contains(&bound) => Err(invalid(BAD_QUANTILES)),
            Role::Quantile => {
                ascending(self.quantile, bound, BAD_QUANTILES)?;
                self.quantile = Some(bound);
                Ok(())
            }
            Role::Sum => once(std::mem::replace(&mut self.sum, true)),
            Role::Count => {
                once(self.count.replace(value).is_some())?;
                match family_kind {
                    FamilyKind::Histogram if !value.is_finite() || value < 0.0 => {
                        Err(invalid(BAD_BUCKETS))
                    }
                    FamilyKind::Summary
                        if !value.is_finite()
                            || value < 0.0
                            || value.fract() != 0.0
                            || value >= 18_446_744_073_709_551_616.0 =>
                    {
                        Err(invalid(BAD_SUMMARY_COUNT))
                    }
                    _ => Ok(()),
                }
            }
            Role::Value | Role::Unknown => once(std::mem::replace(&mut self.value, true)),
        }
    }

    fn close(&self, family_kind: FamilyKind) -> Result<(), Fail> {
        if family_kind != FamilyKind::Histogram {
            return Ok(());
        }
        match (self.bucket, self.count) {
            (Some((bound, all)), Some(count)) if bound == f64::INFINITY && all == count => Ok(()),
            _ => Err(invalid(BAD_BUCKETS)),
        }
    }
}

/// Returns `(# TYPE word, metrics-scope sort rank, reserved bound label)`.
const fn kind(kind: FamilyKind) -> (&'static str, u8, Option<&'static [u8]>) {
    match kind {
        FamilyKind::Counter => ("counter", 0, None),
        FamilyKind::Gauge => ("gauge", 1, None),
        FamilyKind::Histogram => ("histogram", 2, Some(b"le")),
        FamilyKind::Summary => ("summary", 2, Some(b"quantile")),
        _ => ("untyped", 3, None),
    }
}

pub(crate) struct Snapshot<'a> {
    /// `true` for `/metrics` (kind-then-name, sorted series, blank-line separated);
    /// `false` for `/metrics/hooks` (name order, encounter-order samples, no blank lines).
    whole: bool,
    families: Vec<Family<'a>>,
    samples: Vec<Sample>,
    labels: Vec<(Text<'a>, Text<'a>)>,
    held: SecureVec,
    /// Direct-mapped cache from IEEE-754 bound bits to `held` byte range.
    bounds: [Option<(u64, (usize, usize))>; BOUNDS],
    ranked: Vec<usize>,
    /// Label indices sorted by key per sample (parallel to `labels`).
    canon: Vec<usize>,
    /// Sample indices laid out per block in final output order.
    order: Vec<usize>,
}

struct Ranked<'s, 'a> {
    view: &'s Snapshot<'a>,
    family: usize,
    by_name: bool,
}

impl Ord for Ranked<'_, '_> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.view
            .rank(self.family, self.by_name)
            .cmp(&other.view.rank(other.family, other.by_name))
            // Equal ranks keep the order handed.
            .then_with(|| self.family.cmp(&other.family))
    }
}

impl PartialOrd for Ranked<'_, '_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Ranked<'_, '_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Ranked<'_, '_> {}

struct Keyed<'s, 'a> {
    view: &'s Snapshot<'a>,
    label: usize,
}

impl Keyed<'_, '_> {
    fn key(&self) -> &[u8] {
        self.view.get(self.view.labels[self.label].0)
    }
}

impl Ord for Keyed<'_, '_> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key()
            .cmp(other.key())
            .then_with(|| self.label.cmp(&other.label))
    }
}

impl PartialOrd for Keyed<'_, '_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Keyed<'_, '_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Keyed<'_, '_> {}

struct Canon<'s, 'a> {
    view: &'s Snapshot<'a>,
    aside: Option<&'static [u8]>,
    sample: usize,
}

impl Ord for Canon<'_, '_> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.view
            .canonical(self.sample, self.aside)
            .cmp(other.view.canonical(other.sample, other.aside))
            .then_with(|| self.sample.cmp(&other.sample))
    }
}

impl PartialOrd for Canon<'_, '_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Canon<'_, '_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Canon<'_, '_> {}

trait Sink {
    fn put(&mut self, bytes: &[u8]);
}

#[derive(Default)]
struct Count {
    bytes: usize,
    overflowed: bool,
}

impl Sink for Count {
    fn put(&mut self, bytes: &[u8]) {
        match self.bytes.checked_add(bytes.len()) {
            Some(total) => self.bytes = total,
            None => {
                self.bytes = usize::MAX;
                self.overflowed = true;
            }
        }
    }
}

struct Fill<'b>(&'b mut [u8]);

impl Sink for Fill<'_> {
    fn put(&mut self, bytes: &[u8]) {
        let (next, rest) = std::mem::take(&mut self.0).split_at_mut(bytes.len());
        next.copy_from_slice(bytes);
        self.0 = rest;
    }
}

impl<'a> Snapshot<'a> {
    pub(crate) fn with_capacity(
        whole: bool,
        families: usize,
        samples: usize,
        labels: usize,
    ) -> Self {
        Self {
            whole,
            families: Vec::with_capacity(families),
            samples: Vec::with_capacity(samples),
            labels: Vec::with_capacity(labels),
            held: SecureVec::new(),
            bounds: [None; BOUNDS],
            ranked: Vec::with_capacity(families),
            canon: Vec::with_capacity(labels),
            order: Vec::with_capacity(samples),
        }
    }

    fn get(&self, text: Text<'a>) -> &[u8] {
        match text {
            Text::Lent(bytes) => bytes,
            Text::Held(from, to) => &self.held.as_slice()[from..to],
        }
    }

    fn spelled(
        &mut self,
        bytes: &'a [u8],
        spell: impl FnOnce(&mut SecureVec, &[u8]) -> bool,
    ) -> Text<'a> {
        let from = self.held.len();
        if spell(&mut self.held, bytes) {
            Text::Held(from, self.held.len())
        } else {
            Text::Lent(bytes)
        }
    }

    pub(crate) fn label(&mut self, key: &'a str, value: &'a [u8]) {
        let key = self.spelled(key.as_bytes(), |out, bytes| identifier(out, bytes, false));
        let value = self.spelled(value, |out, bytes| text(out, bytes, LABEL));
        self.labels.push((key, value));
    }

    fn bound(&mut self, key: &'static str, bound: f64) {
        let bits = bound.to_bits();
        let slot = bound_slot(bits);
        let known = self
            .bounds
            .get(slot)
            .copied()
            .flatten()
            .filter(|(b, _)| *b == bits);
        let value = if let Some((_, value)) = known {
            value
        } else {
            let from = self.held.len();
            number(&mut self.held, bound);
            let value = (from, self.held.len());
            if let Some(held) = self.bounds.get_mut(slot) {
                *held = Some((bits, value));
            }
            value
        };
        let key = Text::Lent(key.as_bytes());
        self.labels.push((key, Text::Held(value.0, value.1)));
    }

    pub(crate) fn sample(&mut self, role: Role, value: f64, bound: f64) {
        if let Some(key) = spelling(role).1 {
            self.bound(key, bound);
        }
        let labels = self.samples.last().map_or(0, |s| s.labels.end)..self.labels.len();
        let from = self.held.len();
        number(&mut self.held, value);
        self.samples.push(Sample {
            role,
            labels,
            value: from..self.held.len(),
            number: value,
            bound,
        });
    }

    /// Closes a family over accumulated samples; empty `M_HELP` is treated as absent.
    pub(crate) fn family(&mut self, kind: FamilyKind, name: &'a [u8], help: Option<&'a [u8]>) {
        let name = self.spelled(name, |out, bytes| identifier(out, bytes, true));
        let help = help
            .filter(|help| !help.is_empty())
            .map(|help| self.spelled(help, |out, bytes| text(out, bytes, HELP)));
        let samples = self.families.last().map_or(0, |f| f.samples.end)..self.samples.len();
        self.families.push(Family {
            kind,
            name,
            help,
            samples,
        });
    }

    fn rank(&self, f: usize, by_name: bool) -> (u8, &[u8], &'static str) {
        let family = &self.families[f];
        let name = self.get(family.name);
        Self::name_rank(self.whole && !by_name, family.kind, name)
    }

    fn name_rank(whole: bool, family: FamilyKind, name: &[u8]) -> (u8, &[u8], &'static str) {
        match kind(family) {
            (word, rank, _) if whole => (rank, name, word),
            _ => (0, name, ""),
        }
    }

    /// Orders unsorted host families into canonical exposition order while preserving encounter ties.
    /// Uses a min-heap because `slice::sort*` is disallowed on the request path until core pre-sorts snapshots.
    fn rank_families(&mut self) {
        let mut ranked = std::mem::take(&mut self.ranked);
        ranked.clear();
        {
            let view = &*self;
            let mut heap = BinaryHeap::with_capacity(view.families.len());
            for family in 0..view.families.len() {
                heap.push(Reverse(Ranked {
                    view,
                    family,
                    by_name: false,
                }));
            }
            while let Some(Reverse(next)) = heap.pop() {
                ranked.push(next.family);
            }
        }
        self.ranked = ranked;
    }

    fn check_names(&self) -> Result<(), Fail> {
        let mut last: Option<&Family<'a>> = None;
        let mut check_family = |family_idx: usize| -> Result<(), Fail> {
            let family = &self.families[family_idx];
            let name = self.get(family.name);
            if name.is_empty() {
                return Err(invalid(EMPTY_NAME));
            }
            let clash = last.is_some_and(|prev| {
                self.get(prev.name) == name && kind(prev.kind).0 != kind(family.kind).0
            });
            if clash {
                return Err(invalid(KIND_CLASH));
            }
            last = Some(family);
            Ok(())
        };
        if !self.whole {
            for &family in &self.ranked {
                check_family(family)?;
            }
            return Ok(());
        }
        let mut heap = BinaryHeap::with_capacity(self.families.len());
        for family in 0..self.families.len() {
            heap.push(Reverse(Ranked {
                view: self,
                family,
                by_name: true,
            }));
        }
        while let Some(Reverse(next)) = heap.pop() {
            check_family(next.family)?;
        }
        Ok(())
    }

    fn check_samples(&mut self) -> Result<(), Fail> {
        let mut canon = std::mem::take(&mut self.canon);
        canon.clear();
        let checked = self.sort_labels(&mut canon);
        self.canon = canon;
        checked
    }

    fn sort_labels(&self, canon: &mut Vec<usize>) -> Result<(), Fail> {
        let mut keys = BinaryHeap::new();
        for family in &self.families {
            let aside = kind(family.kind).2;
            for sample in &self.samples[family.samples.clone()] {
                if !holds(family.kind, sample.role) {
                    return Err(invalid(ROLE_OUTSIDE_KIND));
                }
                // The role's own bound, when it has one, is the sample's last label.
                let own = sample.labels.end - usize::from(spelling(sample.role).1.is_some());
                for label in sample.labels.clone() {
                    let key = self.get(self.labels[label].0);
                    if key.is_empty() {
                        return Err(invalid(EMPTY_KEY));
                    }
                    if label < own && (Some(key) == aside || key == b"__name__") {
                        return Err(invalid(RESERVED_LABEL));
                    }
                    keys.push(Reverse(Keyed { view: self, label }));
                }
                let mut last = None;
                while let Some(Reverse(next)) = keys.pop() {
                    let key = self.get(self.labels[next.label].0);
                    if last == Some(key) {
                        return Err(invalid(DUPLICATE_LABEL));
                    }
                    last = Some(key);
                    canon.push(next.label);
                }
            }
        }
        debug_assert_eq!(canon.len(), self.labels.len(), "every label is a sample's");
        Ok(())
    }

    fn check_series(&mut self) -> Result<(), Fail> {
        let mut order = std::mem::take(&mut self.order);
        order.clear();
        let checked = self.order_series(&mut order);
        self.order = order;
        checked
    }

    /// Checks every series and lays out `order` block by block.
    fn order_series(&self, order: &mut Vec<usize>) -> Result<(), Fail> {
        let mut checked = Ok(());
        let mut heap = BinaryHeap::new();
        self.blocks(|group, _| {
            if checked.is_ok() {
                checked = self.check_block(group, &mut heap, order);
            }
        });
        checked?;
        debug_assert_eq!(order.len(), self.samples.len(), "every sample is placed");
        // Blocks differ in name, so two of them can only collide through a distribution's reserved
        // suffix (`_count`, `_sum`, `_bucket`), which `check_distribution_names` rejects.
        self.check_distribution_names()
    }

    /// Rejects families whose normalized name collides with a distribution's reserved suffixes,
    /// even when either family has zero samples.
    fn check_distribution_names(&self) -> Result<(), Fail> {
        for family in &self.families {
            let name = self.get(family.name);
            for role in [Role::Count, Role::Sum, Role::Bucket] {
                let Some(base) = name.strip_suffix(spelling(role).0.as_bytes()) else {
                    continue;
                };
                for distribution in [FamilyKind::Histogram, FamilyKind::Summary] {
                    let key = Self::name_rank(self.whole, distribution, base);
                    if let Ok(pos) = self
                        .ranked
                        .binary_search_by(|&f| self.rank(f, false).cmp(&key))
                    {
                        // Hooks rank by name alone, so check the actual kind found.
                        let owner = self.families[self.ranked[pos]].kind;
                        if holds(owner, role) {
                            return Err(invalid(SUFFIX_CLASH));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Checks the series of one block and appends its samples to `order`: `/metrics` in series order,
    /// hooks as handed.
    fn check_block<'s>(
        &'s self,
        group: &[usize],
        heap: &mut BinaryHeap<Reverse<Canon<'s, 'a>>>,
        order: &mut Vec<usize>,
    ) -> Result<(), Fail> {
        let family_kind = self.families[group[0]].kind;
        let aside = kind(family_kind).2;
        heap.clear();
        for &f in group {
            if !self.whole {
                order.extend(self.families[f].samples.clone());
            }
            for sample in self.families[f].samples.clone() {
                heap.push(Reverse(Canon {
                    view: self,
                    aside,
                    sample,
                }));
            }
        }
        let mut series = Series::default();
        let mut first = None;
        while let Some(Reverse(next)) = heap.pop() {
            match first {
                Some(s)
                    if self
                        .canonical(s, aside)
                        .eq(self.canonical(next.sample, aside)) => {}
                Some(_) => {
                    series.close(family_kind)?;
                    series = Series::default();
                    first = Some(next.sample);
                }
                None => first = Some(next.sample),
            }
            series.add(family_kind, &self.samples[next.sample])?;
            if self.whole {
                order.push(next.sample);
            }
        }
        if first.is_some() {
            series.close(family_kind)?;
        }
        Ok(())
    }

    /// Canonical series identity: sorted non-empty labels excluding `aside`.
    fn canonical<'s>(
        &'s self,
        s: usize,
        aside: Option<&'static [u8]>,
    ) -> impl Iterator<Item = (&'s [u8], &'s [u8])> {
        self.canon[self.samples[s].labels.clone()]
            .iter()
            .map(|&label| {
                let (key, value) = self.labels[label];
                (self.get(key), self.get(value))
            })
            .filter(move |&(key, value)| Some(key) != aside && !value.is_empty())
    }

    /// Groups families sharing a wire name (and kind in `/metrics`) into output blocks.
    fn blocks<'s>(&'s self, mut each: impl FnMut(&'s [usize], Range<usize>)) {
        let mut rest = self.ranked.as_slice();
        let mut placed = 0;
        while let Some(&first) = rest.first() {
            let rank = self.rank(first, false);
            let (group, others) = rest.split_at(
                rest.iter()
                    .take_while(|&&f| self.rank(f, false) == rank)
                    .count(),
            );
            let samples: usize = group.iter().map(|&f| self.families[f].samples.len()).sum();
            let rows = placed..placed + samples;
            placed = rows.end;
            each(group, rows);
            rest = others;
        }
    }

    fn write(&self, out: &mut impl Sink) {
        self.blocks(|group, rows| {
            let helped = group.iter().find(|&&f| self.families[f].help.is_some());
            let family = &self.families[*helped.unwrap_or(&group[0])];
            let name = self.get(family.name);
            if let Some(help) = family.help {
                out.put(b"# HELP ");
                out.put(name);
                out.put(b" ");
                out.put(self.get(help));
                out.put(b"\n");
            }
            out.put(b"# TYPE ");
            out.put(name);
            out.put(b" ");
            out.put(kind(family.kind).0.as_bytes());
            out.put(b"\n");
            for row in rows {
                let sample = &self.samples[self.order[row]];
                out.put(name);
                out.put(spelling(sample.role).0.as_bytes());
                let labels = &self.labels[sample.labels.clone()];
                for (i, &(key, value)) in labels.iter().enumerate() {
                    out.put(if i == 0 { b"{" } else { b"," });
                    out.put(self.get(key));
                    out.put(b"=\"");
                    out.put(self.get(value));
                    out.put(b"\"");
                }
                if !labels.is_empty() {
                    out.put(b"}");
                }
                out.put(b" ");
                out.put(&self.held.as_slice()[sample.value.clone()]);
                out.put(b"\n");
            }
            if self.whole {
                out.put(b"\n");
            }
        });
    }

    /// Validates and renders the exposition into an exact-sized `SecureVec`.
    /// Returns `R_INVALID` on malformed snapshots or `F_LIMIT` when output exceeds `limit`.
    pub(crate) fn render(mut self, limit: usize) -> Result<SecureVec, Fail> {
        self.rank_families();
        self.check_names()?;
        self.check_samples()?;
        self.check_series()?;
        let mut size = Count::default();
        self.write(&mut size);
        if size.overflowed || size.bytes > limit {
            return Err(too_large());
        }
        let mut out = SecureVec::zeroed(size.bytes);
        let mut rest = Fill(&mut out);
        self.write(&mut rest);
        debug_assert!(rest.0.is_empty(), "the rendering is the size counted");
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::{Count, FamilyKind, Role, Sink, Snapshot, F_LIMIT};

    #[test]
    fn count_saturates_on_overflow() {
        let mut count = Count {
            bytes: usize::MAX - 1,
            overflowed: false,
        };
        count.put(b"x");
        assert_eq!(count.bytes, usize::MAX);
        assert!(!count.overflowed);

        count.put(b"x");
        assert_eq!(count.bytes, usize::MAX);
        assert!(count.overflowed);
    }

    #[test]
    fn render_accepts_a_body_at_the_limit() {
        let snapshot = || {
            let mut view = Snapshot::with_capacity(true, 1, 1, 0);
            view.sample(Role::Value, 1.0, f64::NAN);
            view.family(FamilyKind::Gauge, b"temperature", None);
            view
        };
        let expected = b"# TYPE temperature gauge\ntemperature 1\n\n";
        let body = snapshot().render(expected.len()).expect("fits exactly");
        assert_eq!(body.as_slice(), expected);

        let Err(fail) = snapshot().render(expected.len() - 1) else {
            panic!("one byte over the limit");
        };
        assert_eq!(fail.code(), F_LIMIT);
    }

    #[test]
    fn common_histogram_bounds_reuse_their_text() {
        let bounds = [0.005, 0.05, 0.5, 1.0, 2.5, 10.0, f64::INFINITY];
        let mut view = Snapshot::with_capacity(true, 0, 0, 2 * bounds.len());
        for bound in bounds {
            view.bound("le", bound);
        }
        let held = view.held.len();
        for bound in bounds {
            view.bound("le", bound);
        }
        assert_eq!(view.held.len(), held);

        let quantiles = [0.0, 0.5, 0.75, 0.9, 0.95, 0.99, 0.999, 1.0];
        let mut qview = Snapshot::with_capacity(true, 0, 0, 2 * quantiles.len());
        for q in quantiles {
            qview.bound("quantile", q);
        }
        let qheld = qview.held.len();
        for q in quantiles {
            qview.bound("quantile", q);
        }
        assert_eq!(qview.held.len(), qheld);
    }

    #[test]
    fn rank_families_preserves_encounter_order_on_ties() {
        let mut view = Snapshot::with_capacity(true, 3, 3, 2);
        view.sample(Role::Value, 1.0, f64::NAN);
        view.family(FamilyKind::Gauge, b"zeta", Some(b"z-help"));
        view.label("i", b"1");
        view.sample(Role::Value, 2.0, f64::NAN);
        view.family(FamilyKind::Counter, b"alpha-a", Some(b"first-help"));
        view.label("i", b"2");
        view.sample(Role::Value, 3.0, f64::NAN);
        view.family(FamilyKind::Counter, b"alpha.a", Some(b"second-help"));
        let body = view.render(4096).expect("renders");
        let text = std::str::from_utf8(body.as_slice()).expect("utf8");
        assert_eq!(
            text,
            "# HELP alpha_a first-help\n# TYPE alpha_a counter\nalpha_a{i=\"1\"} 2\nalpha_a{i=\"2\"} 3\n\n\
             # HELP zeta z-help\n# TYPE zeta gauge\nzeta 1\n\n"
        );
    }

    fn refused(view: Snapshot<'_>) -> (u32, String) {
        let Err(fail) = view.render(4096) else {
            panic!("the view rendered")
        };
        (fail.code(), fail.text().to_string())
    }

    #[test]
    fn one_series_twice_is_refused_whatever_order_its_labels_came_in() {
        for whole in [true, false] {
            let mut view = Snapshot::with_capacity(whole, 2, 2, 4);
            view.label("a", b"1");
            view.label("b", b"2");
            view.sample(Role::Value, 1.0, f64::NAN);
            view.family(FamilyKind::Gauge, b"g.x", None);
            view.label("b", b"2");
            view.label("a", b"1");
            view.sample(Role::Value, 2.0, f64::NAN);
            view.family(FamilyKind::Gauge, b"g-x", None);
            assert_eq!(
                refused(view),
                (super::R_INVALID, super::DUPLICATE_SERIES.to_string()),
                "whole {whole}"
            );
        }
    }

    #[test]
    fn one_wire_name_of_two_kinds_is_refused() {
        for whole in [true, false] {
            let mut view = Snapshot::with_capacity(whole, 2, 2, 0);
            view.sample(Role::Value, 1.0, f64::NAN);
            view.family(FamilyKind::Counter, b"a.b", None);
            view.sample(Role::Value, 2.0, f64::NAN);
            view.family(FamilyKind::Gauge, b"a_b", None);
            assert_eq!(
                refused(view),
                (super::R_INVALID, super::KIND_CLASH.to_string()),
                "whole {whole}"
            );
        }
    }

    #[test]
    fn hook_families_sharing_a_wire_name_are_one_block() {
        let mut view = Snapshot::with_capacity(false, 2, 2, 2);
        view.label("i", b"2");
        view.sample(Role::Value, 2.0, f64::NAN);
        view.family(FamilyKind::Counter, b"b.c", None);
        view.label("i", b"1");
        view.sample(Role::Value, 1.0, f64::NAN);
        view.family(FamilyKind::Counter, b"b_c", Some(b"h"));
        let body = view.render(4096).expect("renders");
        assert_eq!(
            body.as_slice(),
            b"# HELP b_c h\n# TYPE b_c counter\nb_c{i=\"2\"} 2\nb_c{i=\"1\"} 1\n"
        );
    }

    #[test]
    fn declarations_reserve_distribution_suffixes_even_without_samples() {
        use FamilyKind::{Gauge, Histogram, Summary};

        for whole in [true, false] {
            for (base, other, name) in [
                (Histogram, Histogram, "x_count"),
                (Summary, Summary, "x_count"),
                (Histogram, Summary, "x_sum"),
                (Summary, Histogram, "x_sum"),
                (Histogram, Gauge, "x_count"),
                (Histogram, Histogram, "x.bucket"),
            ] {
                for populated in [true, false] {
                    let mut view = Snapshot::with_capacity(whole, 2, 6, 0);
                    for (kind, declared) in [(other, name), (base, "x")] {
                        if kind == Gauge {
                            view.sample(Role::Value, 1.0, f64::NAN);
                        } else if populated {
                            if kind == Histogram {
                                view.sample(Role::Bucket, 1.0, f64::INFINITY);
                            }
                            view.sample(Role::Sum, 1.0, f64::NAN);
                            view.sample(Role::Count, 1.0, f64::NAN);
                        }
                        view.family(kind, declared.as_bytes(), None);
                    }
                    assert_eq!(
                        refused(view),
                        (super::R_INVALID, super::SUFFIX_CLASH.to_string())
                    );
                }
            }
        }
    }

    #[test]
    fn distribution_suffixes_clash_with_gauges_even_with_different_labels() {
        for whole in [true, false] {
            for distribution in [FamilyKind::Histogram, FamilyKind::Summary] {
                for name in ["x_count", "x_sum", "x_bucket"] {
                    let mut view = Snapshot::with_capacity(whole, 2, 4, 2);
                    if distribution == FamilyKind::Histogram {
                        view.sample(Role::Bucket, 1.0, f64::INFINITY);
                    }
                    view.sample(Role::Sum, 2.0, f64::NAN);
                    view.sample(Role::Count, 1.0, f64::NAN);
                    view.family(distribution, b"x", None);
                    view.label("source", b"other");
                    view.sample(Role::Value, 3.0, f64::NAN);
                    view.family(FamilyKind::Gauge, name.as_bytes(), None);
                    if distribution == FamilyKind::Summary && name == "x_bucket" {
                        view.render(4096).expect("summaries have no buckets");
                    } else {
                        assert_eq!(
                            refused(view),
                            (super::R_INVALID, super::SUFFIX_CLASH.to_string())
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn cross_family_suffix_collisions_and_empty_labels_and_reserved_name_are_refused() {
        for whole in [true, false] {
            let mut view = Snapshot::with_capacity(whole, 2, 3, 2);
            view.label("p", b"a");
            view.sample(Role::Bucket, 1.0, f64::INFINITY);
            view.label("p", b"a");
            view.sample(Role::Count, 1.0, f64::NAN);
            view.family(FamilyKind::Histogram, b"latency", None);
            view.label("p", b"a");
            view.sample(Role::Value, 2.0, f64::NAN);
            view.family(FamilyKind::Gauge, b"latency_count", None);
            assert_eq!(
                refused(view),
                (super::R_INVALID, super::SUFFIX_CLASH.to_string()),
                "whole {whole}"
            );
        }

        let mut view = Snapshot::with_capacity(true, 1, 3, 6);
        view.label("b", b"2");
        view.label("a", b"1");
        view.sample(Role::Bucket, 1.0, 0.5);
        view.label("a", b"1");
        view.label("b", b"2");
        view.sample(Role::Bucket, 2.0, f64::INFINITY);
        view.label("a", b"1");
        view.label("b", b"2");
        view.sample(Role::Count, 2.0, f64::NAN);
        view.family(FamilyKind::Histogram, b"lat", None);
        let body = view.render(4096).expect("renders");
        assert_eq!(
            std::str::from_utf8(body.as_slice()).unwrap(),
            "# TYPE lat histogram\n\
             lat_bucket{b=\"2\",a=\"1\",le=\"0.5\"} 1\n\
             lat_bucket{a=\"1\",b=\"2\",le=\"+Inf\"} 2\n\
             lat_count{a=\"1\",b=\"2\"} 2\n\n"
        );

        // Empty-valued label `{room=""}` is equivalent to an absent label `{}`.
        let mut view = Snapshot::with_capacity(true, 1, 2, 1);
        view.sample(Role::Value, 1.0, f64::NAN);
        view.label("room", b"");
        view.sample(Role::Value, 2.0, f64::NAN);
        view.family(FamilyKind::Gauge, b"temperature", None);
        assert_eq!(
            refused(view),
            (super::R_INVALID, super::DUPLICATE_SERIES.to_string())
        );

        let mut view = Snapshot::with_capacity(true, 1, 1, 1);
        view.label("__name__", b"spoof");
        view.sample(Role::Value, 1.0, f64::NAN);
        view.family(FamilyKind::Gauge, b"g", None);
        assert_eq!(
            refused(view),
            (super::R_INVALID, super::RESERVED_LABEL.to_string())
        );
    }
}
