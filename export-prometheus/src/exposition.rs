// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE EXPOSITION ENGINE: one snapshot, viewed in place, rendered in one exactly-sized write.
//!
//! The snapshot's texts are lent by the records core handed over. A text the exposition spells
//! differently (a normalized name, an escaped value, bytes that are not UTF-8) and every number is
//! written once into the view's own buffer, which wipes itself when the view drops. Families,
//! samples and labels live in three flat arenas sized exactly up front, the stable order is lists of
//! indices, and the rendering is counted, then written once into a buffer of exactly that size.
use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::ops::Range;

use busbar_plugin_sdk::typed::export::FamilyKind;
use busbar_plugin_sdk::typed::{failed::F_LIMIT, refused::R_INVALID, Fail, SecureVec};

use crate::encoding::{hook_identifier, identifier, number, text, HELP, LABEL};

const TOO_LARGE: &str = "the rendered snapshot exceeds the export answer limit";
const DUPLICATE_LABEL: &str = "a metric sample has duplicate label names after normalization";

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
    /// What its role adds to its family's name: `_bucket`, `_sum`, `_count`, or nothing.
    suffix: &'static str,
    labels: Range<usize>,
    /// Its value, a range of the view's own buffer.
    value: Range<usize>,
}

/// A family kind's word in `# TYPE`, its place in the host exposition's order (counters, gauges,
/// distributions, then any other), and the label it sets aside from its series: a histogram's
/// `le`, a summary's `quantile`. Other kinds (and a caller's own `quantile` on a histogram, `le`
/// on a summary) key on every label.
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
    /// The host exposition (`/metrics`): identifiers normalized, families by kind then name,
    /// families sharing a wire name one block, each block's series in order, a blank line closing
    /// each block. Otherwise the hook exposition (`/metrics/hooks`): identifiers as handed,
    /// families by name, each family's samples in the order handed, no blank line.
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
    /// The host exposition's samples, block by block, each block's in the order of their series.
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
            .series(self.start, self.aside)
            .cmp(other.view.series(other.start, other.aside))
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

/// A family at its place in the exposition's order.
struct Ranked<'s, 'a> {
    view: &'s Snapshot<'a>,
    family: usize,
}

impl Ord for Ranked<'_, '_> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.view
            .rank(self.family)
            .cmp(&other.view.rank(other.family))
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
            order: Vec::with_capacity(if whole { samples } else { 0 }),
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
        let whole = self.whole;
        let key = self.spelled(key.as_bytes(), |out, bytes| {
            if whole {
                identifier(out, bytes, false)
            } else {
                hook_identifier(out, bytes)
            }
        });
        let value = self.spelled(value, |out, bytes| text(out, bytes, LABEL));
        self.labels.push((key, value));
    }

    /// The label a sample's role writes after its own: a bucket's `le`, a quantile's `quantile`.
    /// A bound written a moment ago is not written again: every series of a histogram repeats the
    /// same few.
    pub(crate) fn bound(&mut self, key: &'static str, bound: f64) {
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

    /// A sample over the labels added since the last one; `suffix` is what its role adds to its
    /// family's name.
    ///
    /// # Errors
    /// REFUSED `R_INVALID` when two labels on the same sample (including a bucket's `le` or a
    /// summary's `quantile`) normalize to the same label name.
    pub(crate) fn sample(&mut self, suffix: &'static str, value: f64) -> Result<(), Fail> {
        let start = self.samples.last().map_or(0, |s| s.labels.end);
        let labels = start..self.labels.len();
        for i in start..labels.end {
            let key = self.get(self.labels[i].0);
            for j in (i + 1)..labels.end {
                if self.get(self.labels[j].0) == key {
                    return Err(Fail::refused_because(R_INVALID, DUPLICATE_LABEL));
                }
            }
        }
        let from = self.held.len();
        number(&mut self.held, value);
        self.samples.push(Sample {
            suffix,
            labels,
            value: from..self.held.len(),
        });
        Ok(())
    }

    /// A family over the samples added since the last one. An empty help is no help (core writes
    /// one for every family).
    pub(crate) fn family(&mut self, kind: FamilyKind, name: &'a [u8], help: Option<&'a [u8]>) {
        let whole = self.whole;
        let name = self.spelled(name, |out, bytes| {
            if whole {
                identifier(out, bytes, true)
            } else {
                hook_identifier(out, bytes)
            }
        });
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
    /// exposition by name.
    fn rank(&self, f: usize) -> (u8, &[u8], &'static str) {
        let family = &self.families[f];
        let name = self.get(family.name);
        match kind(family.kind) {
            (word, rank, _) if self.whole => (rank, name, word),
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
                heap.push(Reverse(Ranked { view, family }));
            }
            while let Some(Reverse(next)) = heap.pop() {
                ranked.push(next.family);
            }
        }
        self.ranked = ranked;
    }

    /// The series of sample `s`: its labels as written, the one named `aside` left out.
    fn series<'s>(
        &'s self,
        s: usize,
        aside: Option<&'static [u8]>,
    ) -> impl Iterator<Item = (&'s [u8], &'s [u8])> {
        self.labels[self.samples[s].labels.clone()]
            .iter()
            .map(|&(key, value)| (self.get(key), self.get(value)))
            .filter(move |&(key, _)| Some(key) != aside)
    }

    /// Every block of the exposition in order, handed to `each` as its families and its samples.
    /// In the host exposition the families sharing a wire name and kind are one block (distinct
    /// raw names can normalize to one), its samples a range of `order`; in the hook exposition
    /// each family is its own block, its samples its own, as handed.
    fn blocks<'s>(&'s self, mut each: impl FnMut(&'s [usize], Range<usize>)) {
        let mut rest = self.ranked.as_slice();
        let mut placed = 0;
        while let Some(&first) = rest.first() {
            let rank = self.rank(first);
            let (group, others) = rest.split_at(if self.whole {
                rest.iter().take_while(|&&f| self.rank(f) == rank).count()
            } else {
                1
            });
            let rows = if self.whole {
                let samples: usize = group.iter().map(|&f| self.families[f].samples.len()).sum();
                placed..placed + samples
            } else {
                self.families[first].samples.clone()
            };
            placed = rows.end;
            each(group, rows);
            rest = others;
        }
    }

    /// Lay out each host block's samples in series order. Keep consecutive samples of one series
    /// together, such as a histogram's buckets, sum and count.
    fn place(&mut self) {
        let mut order = std::mem::take(&mut self.order);
        {
            let view = &*self;
            let mut largest_block = 0;
            view.blocks(|_, rows| largest_block = largest_block.max(rows.len()));
            let mut runs = BinaryHeap::with_capacity(largest_block);
            view.blocks(|group, _| {
                let aside = kind(view.families[group[0]].kind).2;
                for &f in group {
                    let mut rest = view.families[f].samples.clone();
                    while let Some(start) = rest.next() {
                        let same = |&n: &usize| view.series(n, aside).eq(view.series(start, aside));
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
                let sample = &self.samples[if self.whole { self.order[row] } else { row }];
                out.put(name);
                out.put(sample.suffix.as_bytes());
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
    /// FAILED `F_LIMIT` when it is larger than `limit` bytes; no buffer is allocated for it then.
    pub(crate) fn render(mut self, limit: usize) -> Result<SecureVec, Fail> {
        self.rank_families();
        if self.whole {
            self.place();
        }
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
    use super::{Count, FamilyKind, Sink, Snapshot, F_LIMIT};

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
            view.sample("", 1.0).expect("valid sample");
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
        let mut view = Snapshot::with_capacity(true, 3, 3, 0);
        view.sample("", 1.0).expect("valid sample");
        view.family(FamilyKind::Gauge, b"zeta", Some(b"z-help"));
        view.sample("", 2.0).expect("valid sample");
        view.family(FamilyKind::Counter, b"alpha-a", Some(b"first-help"));
        view.sample("", 3.0).expect("valid sample");
        view.family(FamilyKind::Counter, b"alpha.a", Some(b"second-help"));
        let body = view.render(4096).expect("renders");
        let text = std::str::from_utf8(body.as_slice()).expect("utf8");
        assert_eq!(
            text,
            "# HELP alpha_a first-help\n# TYPE alpha_a counter\nalpha_a 2\nalpha_a 3\n\n\
             # HELP zeta z-help\n# TYPE zeta gauge\nzeta 1\n\n"
        );
    }
}
