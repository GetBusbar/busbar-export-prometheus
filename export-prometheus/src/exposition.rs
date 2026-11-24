// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE EXPOSITION ENGINE: one snapshot, viewed in place, rendered in one exactly-sized write.
//!
//! The snapshot's texts are lent by the records core handed over. A text the exposition spells
//! differently (a normalized name, an escaped value, bytes that are not UTF-8) and every number is
//! written once into the view's own buffer, which wipes itself when the view drops. Families,
//! samples and labels live in three flat arenas sized exactly up front, the stable order is lists of
//! indices, and the rendering is counted, then written once into a buffer of exactly that size.
use std::ops::Range;

use busbar_plugin_abi::export::{FAMILY_COUNTER, FAMILY_GAUGE, FAMILY_HISTOGRAM, FAMILY_SUMMARY};
use busbar_plugin_abi::fail::failed::F_LIMIT;
use busbar_plugin_abi::fail::Fail;
use busbar_plugin_abi::secure::SecureVec;

use crate::encoding::{identifier, number, text, HELP, LABEL, VERBATIM};

const TOO_LARGE: &str = "the rendered snapshot exceeds the export answer limit";

pub(crate) const BUCKET_BOUND_LABEL: &[u8] = b"le";
pub(crate) const QUANTILE_BOUND_LABEL: &[u8] = b"quantile";

/// The slot index width of the bound cache.
const BOUND_SLOT_BITS: u32 = 4;
/// How many bounds the view remembers (one slot each, picked by the bound's bits).
const BOUNDS: usize = 1 << BOUND_SLOT_BITS;

/// The slot of `bits` (a bound's IEEE bits): the high bits of the Fibonacci hash. The low bits
/// only depend on the low bits of the input, which are often zero for histogram bounds.
fn bound_slot(bits: u64) -> usize {
    (bits.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (u64::BITS - BOUND_SLOT_BITS)) as usize
}

/// A text of the view: lent by the snapshot, or a range of the view's own buffer.
#[derive(Clone, Copy)]
enum Text<'a> {
    Lent(&'a [u8]),
    Held(usize, usize),
}

struct Family<'a> {
    kind: u32,
    name: Text<'a>,
    help: Option<Text<'a>>,
    samples: Range<usize>,
}

/// What a sample role adds to its family's name.
pub(crate) enum Suffix {
    None,
    Bucket,
    Sum,
    Count,
}

impl Suffix {
    const fn as_bytes(&self) -> &'static [u8] {
        match self {
            Self::None => b"",
            Self::Bucket => b"_bucket",
            Self::Sum => b"_sum",
            Self::Count => b"_count",
        }
    }
}

struct Sample {
    suffix: Suffix,
    labels: Range<usize>,
    /// Its value, a range of the view's own buffer.
    value: Range<usize>,
}

/// A family kind's word in `# TYPE`, its place in the host exposition's order (counters, gauges,
/// distributions, then any other), and the label it sets aside from its series: a histogram's
/// `le`, a summary's `quantile`. Other kinds (and a caller's own `quantile` on a histogram, `le`
/// on a summary) key on every label.
const fn kind(kind: u32) -> (&'static str, u8, Option<&'static [u8]>) {
    match kind {
        FAMILY_COUNTER => ("counter", 0, None),
        FAMILY_GAUGE => ("gauge", 1, None),
        FAMILY_HISTOGRAM => ("histogram", 2, Some(BUCKET_BOUND_LABEL)),
        FAMILY_SUMMARY => ("summary", 2, Some(QUANTILE_BOUND_LABEL)),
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
    /// The families in the exposition's order, each placed as it is added.
    ranked: Vec<usize>,
}

/// Where the rendering goes: its size counted, then its bytes written.
trait Sink {
    fn put(&mut self, bytes: &[u8]);
}

struct Count(usize);

impl Sink for Count {
    fn put(&mut self, bytes: &[u8]) {
        self.0 = self
            .0
            .checked_add(bytes.len())
            .expect("metric rendering size overflow");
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
            whole && identifier(out, bytes, false)
        });
        let value = self.spelled(value, |out, bytes| text(out, bytes, LABEL));
        self.labels.push((key, value));
    }

    /// The label a sample's role writes after its own: a bucket's `le`, a quantile's `quantile`.
    /// A bound written a moment ago is not written again: every series of a histogram repeats the
    /// same few.
    pub(crate) fn bound(&mut self, key: &'static [u8], bound: f64) {
        let bits = bound.to_bits();
        let cached = &mut self.bounds[bound_slot(bits)];
        let value = match *cached {
            Some((cached_bits, value)) if cached_bits == bits => value,
            _ => {
                let from = self.held.len();
                number(&mut self.held, bound);
                let value = (from, self.held.len());
                *cached = Some((bits, value));
                value
            }
        };
        let key = Text::Lent(key);
        self.labels.push((key, Text::Held(value.0, value.1)));
    }

    /// A sample over the labels added since the last one; `suffix` is what its role adds to its
    /// family's name.
    pub(crate) fn sample(&mut self, suffix: Suffix, value: f64) {
        let labels = self.samples.last().map_or(0, |s| s.labels.end)..self.labels.len();
        let from = self.held.len();
        number(&mut self.held, value);
        self.samples.push(Sample {
            suffix,
            labels,
            value: from..self.held.len(),
        });
    }

    /// A family over the samples added since the last one, placed in the exposition's order after
    /// every family that orders before it or equal to it: equal families keep the order handed. An
    /// empty help is no help (core writes one for every family).
    pub(crate) fn family(&mut self, kind: u32, name: &'a [u8], help: Option<&'a [u8]>) {
        let whole = self.whole;
        let name = self.spelled(name, |out, bytes| {
            if whole {
                identifier(out, bytes, true)
            } else {
                text(out, bytes, VERBATIM)
            }
        });
        let help = help
            .filter(|help| !help.is_empty())
            .map(|help| self.spelled(help, |out, bytes| text(out, bytes, HELP)));
        let samples = self.families.last().map_or(0, |f| f.samples.end)..self.samples.len();
        let index = self.families.len();
        self.families.push(Family {
            kind,
            name,
            help,
            samples,
        });
        let rank = self.rank(index);
        let at = self.ranked.partition_point(|&f| self.rank(f) <= rank);
        self.ranked.insert(at, index);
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

    /// The series of sample `s`: its labels as written, the one named `aside` left out.
    fn series<'s>(
        &'s self,
        s: usize,
        aside: Option<&'static [u8]>,
    ) -> impl Iterator<Item = (&'s [u8], &'s [u8])> {
        self.labels[self.samples[s].labels.clone()]
            .iter()
            .filter_map(move |&(key, value)| {
                let key = self.get(key);
                (Some(key) != aside).then(|| (key, self.get(value)))
            })
    }

    /// The families in each block, in exposition order. A host block groups families sharing a wire
    /// name and kind; each hook family is its own block.
    fn blocks(&self) -> impl Iterator<Item = &[usize]> {
        let mut rest = self.ranked.as_slice();
        std::iter::from_fn(move || {
            let (&first, tail) = rest.split_first()?;
            let families = if self.whole {
                let rank = self.rank(first);
                1 + tail.iter().take_while(|&&f| self.rank(f) == rank).count()
            } else {
                1
            };
            let (group, others) = rest.split_at(families);
            rest = others;
            Some(group)
        })
    }

    /// Lay out the host exposition's samples: each block's, family by family as handed, each
    /// placed after every one whose series orders before it or equal to it, so duplicates and
    /// equal series keep the order handed. A run of one series (a histogram's buckets, sum and
    /// count) is placed whole.
    fn ordered_samples(&self) -> Vec<usize> {
        let mut order = Vec::with_capacity(self.samples.len());
        for group in self.blocks() {
            let start = order.len();
            let aside = kind(self.families[group[0]].kind).2;
            for &f in group {
                let mut rest = self.families[f].samples.clone();
                while let Some(s) = rest.next() {
                    let same = |&n: &usize| self.series(n, aside).eq(self.series(s, aside));
                    let run = s..s + 1 + rest.clone().take_while(same).count();
                    let before = |&o: &usize| self.series(o, aside).le(self.series(s, aside));
                    let at = start + order[start..].partition_point(before);
                    rest.start = run.end;
                    order.splice(at..at, run);
                }
            }
        }
        order
    }

    /// The rendering into `out`: per block `# HELP` (the first of its families that has one),
    /// `# TYPE`, the samples, and a blank line when the exposition closes blocks with one.
    /// Counting can visit the samples as handed because their order does not affect the size.
    fn write(&self, out: &mut impl Sink, mut order: Option<&[usize]>) {
        for group in self.blocks() {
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
            if let Some(remaining) = order {
                let count = group.iter().map(|&f| self.families[f].samples.len()).sum();
                let (rows, rest) = remaining.split_at(count);
                self.write_samples(out, name, rows.iter().copied());
                order = Some(rest);
            } else {
                for &f in group {
                    self.write_samples(out, name, self.families[f].samples.clone());
                }
            }
            if self.whole {
                out.put(b"\n");
            }
        }
    }

    fn write_samples(&self, out: &mut impl Sink, name: &[u8], rows: impl Iterator<Item = usize>) {
        for row in rows {
            let sample = &self.samples[row];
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
    }

    /// The exposition, in a buffer of exactly its size.
    ///
    /// # Errors
    /// FAILED `F_LIMIT` when it is larger than `limit` bytes, before ordering the samples or
    /// allocating the answer.
    pub(crate) fn render(&self, limit: usize) -> Result<SecureVec, Fail> {
        let mut size = Count(0);
        self.write(&mut size, None);
        if size.0 > limit {
            return Err(Fail::failed_because(F_LIMIT, TOO_LARGE));
        }
        let order = self.whole.then(|| self.ordered_samples());
        let mut out = SecureVec::zeroed(size.0);
        let mut rest = Fill(&mut out);
        self.write(&mut rest, order.as_deref());
        debug_assert!(rest.0.is_empty(), "the rendering is the size counted");
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::{Snapshot, BUCKET_BOUND_LABEL};

    #[test]
    fn repeated_integral_histogram_bounds_reuse_their_text() {
        let mut view = Snapshot::with_capacity(true, 0, 0, 8);
        let bounds = [1.0, 2.0, 4.0, 8.0];
        for bound in bounds {
            view.bound(BUCKET_BOUND_LABEL, bound);
        }
        let stored = view.held.len();
        for bound in bounds {
            view.bound(BUCKET_BOUND_LABEL, bound);
        }
        assert_eq!(view.held.len(), stored);
    }
}
