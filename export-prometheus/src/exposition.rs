// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE EXPOSITION ENGINE: one snapshot, viewed in place, rendered in one exactly-sized write.
//!
//! The snapshot's texts are lent by the records core handed over. A text the exposition spells
//! differently (a normalized name, an escaped value, bytes that are not UTF-8) and every number is
//! written once into the view's own buffer, which wipes itself when the view drops. Families,
//! samples and labels live in three flat arenas sized exactly up front, the stable order is lists of
//! indices, and the rendering is counted, then written once into a buffer of exactly that size.
//! Before it is counted the view is checked: a snapshot no Prometheus parser reads as one meaning
//! (a name two kinds claim, a series twice, a broken distribution) is refused `R_INVALID`.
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

/// How many bounds the view remembers (one slot each, picked by the bound's bits).
const BOUNDS: usize = 16;

/// The slot of `bits` (a bound's IEEE bits), using the high bits of their Fibonacci hash.
fn bound_slot(bits: u64) -> usize {
    const _: () = assert!(BOUNDS > 1 && BOUNDS.is_power_of_two());
    let mixed = bits.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (mixed >> (u64::BITS - BOUNDS.ilog2())) as usize
}

/// A text of the view: lent by the snapshot, or a range of the view's own buffer.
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
    /// Its value, a range of the view's own buffer.
    value: Range<usize>,
    /// Its value and bound as numbers, for the series checks.
    number: f64,
    bound: f64,
}

/// What `role` adds to its family's name (`_bucket`, `_sum`, `_count`, or nothing), and the label
/// it writes its bound as (a bucket's `le`, a quantile's `quantile`).
const fn spelling(role: Role) -> (&'static str, Option<&'static str>) {
    match role {
        Role::Bucket => ("_bucket", Some("le")),
        Role::Quantile => ("", Some("quantile")),
        Role::Sum => ("_sum", None),
        Role::Count => ("_count", None),
        Role::Value | Role::Unknown => ("", None),
    }
}

/// Whether a family of `kind` holds samples of `role`.
fn holds(kind: FamilyKind, role: Role) -> bool {
    match kind {
        FamilyKind::Histogram => matches!(role, Role::Bucket | Role::Sum | Role::Count),
        FamilyKind::Summary => matches!(role, Role::Quantile | Role::Sum | Role::Count),
        _ => role == Role::Value,
    }
}

/// A role a series holds once, `seen` before.
fn once(seen: bool) -> Result<(), Fail> {
    if seen {
        Err(invalid(DUPLICATE_SERIES))
    } else {
        Ok(())
    }
}

/// A bound `next` after `last` in a series that holds each bound once, ascending.
fn ascending(last: Option<f64>, next: f64, bad: &'static str) -> Result<(), Fail> {
    match last {
        Some(last) if next == last => Err(invalid(DUPLICATE_SERIES)),
        Some(last) if next < last => Err(invalid(bad)),
        _ => Ok(()),
    }
}

/// What one series of a block has shown so far, in the order handed.
#[derive(Default)]
struct Series {
    value: bool,
    sum: bool,
    count: Option<f64>,
    /// The last bucket's bound and value.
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

    /// A populated histogram series closes with its `+Inf` bucket holding its count.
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

/// A family kind's word in `# TYPE`, its place in the host exposition's order (counters, gauges,
/// distributions, then any other), and the label it sets aside from its series: a histogram's
/// `le`, a summary's `quantile`, which only the kind writes. Other kinds key on every label.
const fn kind(kind: FamilyKind) -> (&'static str, u8, Option<&'static [u8]>) {
    match kind {
        FamilyKind::Counter => ("counter", 0, None),
        FamilyKind::Gauge => ("gauge", 1, None),
        FamilyKind::Histogram => ("histogram", 2, Some(b"le")),
        FamilyKind::Summary => ("summary", 2, Some(b"quantile")),
        _ => ("untyped", 3, None),
    }
}

/// A snapshot viewed for rendering, every text as the exposition spells it.
pub(crate) struct Snapshot<'a> {
    /// The host exposition (`/metrics`): families by kind then name, families sharing a wire name
    /// one block, each block's series in order, a blank line closing each block. Otherwise the hook
    /// exposition (`/metrics/hooks`): families by name, families sharing a name one block, its
    /// samples in the order handed, no blank line. Both normalize identifiers.
    whole: bool,
    families: Vec<Family<'a>>,
    samples: Vec<Sample>,
    labels: Vec<(Text<'a>, Text<'a>)>,
    /// Every text the view wrote itself.
    held: SecureVec,
    /// The bounds written, each with where `held` has its text, in the slot [`bound_slot`] names: a
    /// bound is found by its slot, never by a scan, and a bound that lands in an occupied slot
    /// replaces what was there.
    bounds: [Option<(u64, (usize, usize))>; BOUNDS],
    /// The families in the exposition's order, laid out after decoding.
    ranked: Vec<usize>,
    /// Each sample's labels by key (laid out as `labels`), so the checks ignore the order handed.
    canon: Vec<usize>,
    /// The samples, block by block, each block's in the order it writes them.
    order: Vec<usize>,
}

/// Consecutive samples of the same series within a family. The first sample represents the run.
struct SeriesRun<'s, 'a> {
    view: &'s Snapshot<'a>,
    aside: Option<&'static [u8]>,
    start: usize,
    end: usize,
}

impl Ord for SeriesRun<'_, '_> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.view
            .canonical(self.start, self.aside)
            .cmp(other.view.canonical(other.start, other.aside))
            // Equal series keep their encounter order, even across families.
            .then_with(|| self.start.cmp(&other.start))
    }
}

impl PartialOrd for SeriesRun<'_, '_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for SeriesRun<'_, '_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for SeriesRun<'_, '_> {}

/// A family at its place in the exposition's order, or (`by_name`) in the order of names alone.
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

/// A label of one sample, in the order of its key as written.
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

/// A sample of a block, in the order of its series whatever order its labels came in, then handed.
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

/// A sample identified by its final wire metric name (including role suffix) and full canonical
/// label set, for detecting cross-family duplicate wire series.
struct WireSeries<'s, 'a> {
    view: &'s Snapshot<'a>,
    family: usize,
    sample: usize,
}

impl WireSeries<'_, '_> {
    fn wire_name(&self) -> (&[u8], &[u8]) {
        let base = self.view.get(self.view.families[self.family].name);
        let suffix = spelling(self.view.samples[self.sample].role).0.as_bytes();
        (base, suffix)
    }

    fn same_identity(&self, other: &Self) -> bool {
        let (ab, asfx) = self.wire_name();
        let (bb, bsfx) = other.wire_name();
        ab.iter().chain(asfx).eq(bb.iter().chain(bsfx))
            && self
                .view
                .canonical(self.sample, None)
                .eq(other.view.canonical(other.sample, None))
    }
}

impl Ord for WireSeries<'_, '_> {
    fn cmp(&self, other: &Self) -> Ordering {
        let (ab, asfx) = self.wire_name();
        let (bb, bsfx) = other.wire_name();
        ab.iter()
            .chain(asfx)
            .cmp(bb.iter().chain(bsfx))
            .then_with(|| {
                self.view
                    .canonical(self.sample, None)
                    .cmp(other.view.canonical(other.sample, None))
            })
            .then_with(|| self.sample.cmp(&other.sample))
    }
}

impl PartialOrd for WireSeries<'_, '_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for WireSeries<'_, '_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for WireSeries<'_, '_> {}

/// Where the rendering goes: its size counted, then its bytes written.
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

/// The rest of the answer's buffer, filled from its start.
struct Fill<'b>(&'b mut [u8]);

impl Sink for Fill<'_> {
    fn put(&mut self, bytes: &[u8]) {
        let (next, rest) = std::mem::take(&mut self.0).split_at_mut(bytes.len());
        next.copy_from_slice(bytes);
        self.0 = rest;
    }
}

impl<'a> Snapshot<'a> {
    /// An empty view of the host exposition (`whole`) or the hook exposition, sized for `families`,
    /// `samples` and `labels` in total.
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

    /// `bytes` as `spell` writes them, lent as they are when it writes nothing.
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

    /// The next label of the sample being added.
    pub(crate) fn label(&mut self, key: &'a str, value: &'a [u8]) {
        let key = self.spelled(key.as_bytes(), |out, bytes| identifier(out, bytes, false));
        let value = self.spelled(value, |out, bytes| text(out, bytes, LABEL));
        self.labels.push((key, value));
    }

    /// The label a sample's role writes after its own: a bucket's `le`, a quantile's `quantile`.
    /// A bound written a moment ago is not written again: every series of a histogram repeats the
    /// same few.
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

    /// A sample of `role` over the labels added since the last one, then the label its `bound` is
    /// written as when its role has one.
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

    /// A family over the samples added since the last one. An empty help is no help (core writes
    /// one for every family).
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

    /// Where family `f` orders: in the host exposition by kind, name, then kind word; in the hook
    /// exposition (or `by_name`) by name.
    fn rank(&self, f: usize, by_name: bool) -> (u8, &[u8], &'static str) {
        let family = &self.families[f];
        let name = self.get(family.name);
        match kind(family.kind) {
            (word, rank, _) if self.whole && !by_name => (rank, name, word),
            _ => (0, name, ""),
        }
    }

    /// Lay out families by wire rank, breaking ties by the order handed. A min-heap keyed by (rank,
    /// index) yields them in order, as `place` does for series: no sort on the request path.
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

    /// Every family is named, and families sharing a wire name share its `# TYPE` word: a parser
    /// refuses a second `# TYPE` for one name.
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

    /// Every sample has a role its family's kind holds and named, distinct label keys, none the
    /// one its kind writes itself; `canon` is laid out as each sample's labels by key.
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

    /// Within each block no two samples are one series, every distribution series is whole, and
    /// across all families no two samples share a final wire name and canonical label set.
    fn check_series(&self) -> Result<(), Fail> {
        let mut checked = Ok(());
        let mut heap = BinaryHeap::new();
        self.blocks(|group, _| {
            if checked.is_ok() {
                checked = self.check_block(group, &mut heap);
            }
        });
        checked?;
        self.check_cross_family_series()
    }

    fn check_cross_family_series(&self) -> Result<(), Fail> {
        let mut heap = BinaryHeap::with_capacity(self.samples.len());
        for (family, fam) in self.families.iter().enumerate() {
            for sample in fam.samples.clone() {
                heap.push(Reverse(WireSeries {
                    view: self,
                    family,
                    sample,
                }));
            }
        }
        let mut prev: Option<WireSeries<'_, '_>> = None;
        while let Some(Reverse(next)) = heap.pop() {
            if let Some(p) = &prev {
                if p.same_identity(&next) {
                    return Err(invalid(DUPLICATE_SERIES));
                }
            }
            prev = Some(next);
        }
        Ok(())
    }

    fn check_block<'s>(
        &'s self,
        group: &[usize],
        heap: &mut BinaryHeap<Reverse<Canon<'s, 'a>>>,
    ) -> Result<(), Fail> {
        let family_kind = self.families[group[0]].kind;
        let aside = kind(family_kind).2;
        heap.clear();
        for &f in group {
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
        }
        if first.is_some() {
            series.close(family_kind)?;
        }
        Ok(())
    }

    /// The series of sample `s` whatever order its labels came in: its labels by key, the one
    /// named `aside` and empty-valued labels left out.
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

    /// Every block of the exposition in order, handed to `each` as its families and its range of
    /// `order`: the families sharing a wire name (and, in the host exposition, a kind) are one
    /// block, as distinct raw names can normalize to one.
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

    /// Lay out each block's samples: in the host exposition in series order, consecutive samples
    /// of one series kept together (a histogram's buckets, sum and count); in the hook exposition
    /// family after family, each as handed.
    fn place(&mut self) {
        let mut order = std::mem::take(&mut self.order);
        order.clear();
        {
            let view = &*self;
            // Grows to the most runs one block holds, then is reused.
            let mut runs = BinaryHeap::new();
            view.blocks(|group, _| {
                if !view.whole {
                    for &f in group {
                        order.extend(view.families[f].samples.clone());
                    }
                    return;
                }
                let aside = kind(view.families[group[0]].kind).2;
                for &f in group {
                    let mut rest = view.families[f].samples.clone();
                    while let Some(start) = rest.next() {
                        let same =
                            |&n: &usize| view.canonical(n, aside).eq(view.canonical(start, aside));
                        let end = start + 1 + rest.clone().take_while(same).count();
                        runs.push(Reverse(SeriesRun {
                            view,
                            aside,
                            start,
                            end,
                        }));
                        rest.start = end;
                    }
                }
                while let Some(Reverse(run)) = runs.pop() {
                    order.extend(run.start..run.end);
                }
            });
        }
        self.order = order;
    }

    /// The rendering into `out`: per block `# HELP` (the first of its families that has one),
    /// `# TYPE`, the samples, and a blank line when the exposition closes blocks with one.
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

    /// The exposition, in a buffer of exactly its size.
    ///
    /// # Errors
    /// REFUSED `R_INVALID` for a snapshot the checks above refuse; FAILED `F_LIMIT` when it is
    /// larger than `limit` bytes, no buffer allocated for it then.
    pub(crate) fn render(mut self, limit: usize) -> Result<SecureVec, Fail> {
        self.rank_families();
        self.check_names()?;
        self.check_samples()?;
        self.check_series()?;
        self.place();
        let mut size = Count::default();
        self.write(&mut size);
        if size.overflowed || size.bytes > limit {
            return Err(Fail::failed_because(F_LIMIT, TOO_LARGE));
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
        let bounds = [1.0, 2.0, 4.0, f64::INFINITY];
        let mut view = Snapshot::with_capacity(true, 0, 0, 2 * bounds.len());
        for bound in bounds {
            view.bound("le", bound);
        }
        let held = view.held.len();
        for bound in bounds {
            view.bound("le", bound);
        }
        assert_eq!(view.held.len(), held);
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

    /// The refusal of `view` rendered: its code and words.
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
    fn cross_family_suffix_collisions_and_empty_labels_and_reserved_name_are_refused() {
        // M1: histogram `latency` `_count` collides with gauge `latency_count` with identical labels.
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
                (super::R_INVALID, super::DUPLICATE_SERIES.to_string()),
                "whole {whole}"
            );
        }

        // M2: reordered labels across buckets of one series still render in ascending bucket order.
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

        // M5: empty-valued label `{room=""}` is the same series as absent `{}`.
        let mut view = Snapshot::with_capacity(true, 1, 2, 1);
        view.sample(Role::Value, 1.0, f64::NAN);
        view.label("room", b"");
        view.sample(Role::Value, 2.0, f64::NAN);
        view.family(FamilyKind::Gauge, b"temperature", None);
        assert_eq!(
            refused(view),
            (super::R_INVALID, super::DUPLICATE_SERIES.to_string())
        );

        // M6: `__name__` is reserved on all kinds.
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
