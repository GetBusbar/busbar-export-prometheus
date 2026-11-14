// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE EXPOSITION ENGINE: one snapshot, viewed in place, rendered in one exactly-sized write.
//!
//! The snapshot's texts are BORROWED from whoever holds them (the SDK's decoded families for
//! `serve`, the host's lent records for `scrape`); only a text that normalization or escaping
//! changes is copied, and that copy is wiped when the view drops. Families, samples and labels
//! live in three flat arenas sized exactly up front, the stable order is a list of indices, and
//! the rendering is counted first, then written once into a buffer of exactly that size (or
//! straight into the host's buffer), so no private prefix is ever reallocated.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::ops::Range;

use zeroize::Zeroize;

use crate::encoding::{escaped, sanitized};

/// One family, viewed: its wire name and help, its kind word, its samples' range.
struct Family<'a> {
    name: Cow<'a, str>,
    kind: &'a str,
    help: Option<Cow<'a, str>>,
    samples: Range<usize>,
}

/// One sample, viewed: its wire name, its value as written, its labels' range.
struct Sample<'a> {
    name: Cow<'a, str>,
    value: Cow<'a, str>,
    labels: Range<usize>,
}

/// A snapshot viewed for rendering, every identifier normalized (when `names`) and every label
/// value and help text escaped as the exposition spells them.
pub(crate) struct Snapshot<'a> {
    names: bool,
    families: Vec<Family<'a>>,
    samples: Vec<Sample<'a>>,
    labels: Vec<(Cow<'a, str>, Cow<'a, str>)>,
}

/// Wipe a text this view copied; a borrowed text stays its owner's to wipe.
fn wipe(text: &mut Cow<'_, str>) {
    if let Cow::Owned(s) = text {
        s.zeroize();
    }
}

impl Drop for Snapshot<'_> {
    fn drop(&mut self) {
        for f in &mut self.families {
            wipe(&mut f.name);
            if let Some(help) = &mut f.help {
                wipe(help);
            }
        }
        for s in &mut self.samples {
            wipe(&mut s.name);
            wipe(&mut s.value);
        }
        for (k, v) in &mut self.labels {
            wipe(k);
            wipe(v);
        }
    }
}

/// Whether [`sanitized`] would hand `s` back unchanged: every byte ASCII and legal where it
/// stands (a non-ASCII character is always replaced, so an ASCII-only check is exact).
fn clean_name(s: &str, colon: bool) -> bool {
    let legal = |b: u8| b.is_ascii_alphabetic() || b == b'_' || (colon && b == b':');
    match s.as_bytes().split_first() {
        None => true,
        Some((&first, rest)) => {
            legal(first) && rest.iter().all(|&b| legal(b) || b.is_ascii_digit())
        }
    }
}

/// Whether [`escaped`] would hand `s` back unchanged: no byte it escapes.
fn clean_text(s: &str, quotes: bool) -> bool {
    !s.bytes()
        .any(|b| b == b'\n' || b == b'\\' || (quotes && b == b'"'))
}

/// `text` as the exposition spells a name: unchanged (borrowed) when already legal.
fn name<'a>(mut text: Cow<'a, str>, normalize: bool, colon: bool) -> Cow<'a, str> {
    if !normalize || clean_name(&text, colon) {
        return text;
    }
    let out = sanitized(&text, colon);
    wipe(&mut text);
    Cow::Owned(out)
}

/// `text` as the exposition spells a label value (`quotes`) or a help text.
fn text<'a>(mut text: Cow<'a, str>, quotes: bool) -> Cow<'a, str> {
    if clean_text(&text, quotes) {
        return text;
    }
    let out = escaped(&text, quotes);
    wipe(&mut text);
    Cow::Owned(out)
}

impl<'a> Snapshot<'a> {
    /// An empty view sized for `families`, `samples` and `labels` in total; identifiers are
    /// normalized when `names` (the host exposition), kept as handed otherwise (hooks).
    pub(crate) fn with_capacity(
        names: bool,
        families: usize,
        samples: usize,
        labels: usize,
    ) -> Self {
        Self {
            names,
            families: Vec::with_capacity(families),
            samples: Vec::with_capacity(samples),
            labels: Vec::with_capacity(labels),
        }
    }

    /// Open the next family; the samples added after it are its own.
    pub(crate) fn family(&mut self, raw: Cow<'a, str>, kind: &'a str, help: Option<Cow<'a, str>>) {
        let at = self.samples.len();
        let name = name(raw, self.names, true);
        self.families.push(Family {
            name,
            kind,
            help: help.map(|h| text(h, false)),
            samples: at..at,
        });
    }

    /// Open the next sample of the last family (its value is set by [`Self::value`]).
    pub(crate) fn sample(&mut self, raw: Cow<'a, str>) {
        let at = self.labels.len();
        let name = name(raw, self.names, true);
        self.samples.push(Sample {
            name,
            value: Cow::Borrowed(""),
            labels: at..at,
        });
        if let Some(f) = self.families.last_mut() {
            f.samples.end = self.samples.len();
        }
    }

    /// The next label of the last sample.
    pub(crate) fn label(&mut self, key: Cow<'a, str>, value: Cow<'a, str>) {
        let key = name(key, self.names, false);
        let value = text(value, true);
        self.labels.push((key, value));
        if let Some(s) = self.samples.last_mut() {
            s.labels.end = self.labels.len();
        }
    }

    /// The last sample's value, as written.
    pub(crate) fn value(&mut self, value: Cow<'a, str>) {
        if let Some(s) = self.samples.last_mut() {
            let mut old = std::mem::replace(&mut s.value, value);
            wipe(&mut old);
        }
    }

    fn labels_of(&self, s: &Sample<'a>) -> &[(Cow<'a, str>, Cow<'a, str>)] {
        &self.labels[s.labels.clone()]
    }
}

/// Where the rendering goes: an owned buffer, or the host's buffer.
pub(crate) trait Sink {
    fn put(&mut self, s: &str);
}

/// The exact rendered size.
struct Count(usize);

impl Count {
    fn add(&mut self, n: usize) {
        self.0 = self
            .0
            .checked_add(n)
            .expect("metric rendering size overflow");
    }
}

impl Sink for String {
    fn put(&mut self, s: &str) {
        self.push_str(s);
    }
}

impl Sink for busbar_contract::abi::sdk::HostBuf<'_, u8> {
    fn put(&mut self, s: &str) {
        self.extend(s.as_bytes());
    }
}

/// One family block of the rendering: the family whose header it writes, and its samples, as a
/// range of [`Plan::order`].
struct Block {
    header: usize,
    samples: Range<usize>,
}

/// The rendering's stable order over a [`Snapshot`]: which header each block writes and which
/// samples, in what order.
pub(crate) struct Plan<'s, 'a> {
    snapshot: &'s Snapshot<'a>,
    blocks: Vec<Block>,
    order: Vec<usize>,
    blank_line: bool,
}

/// A family kind's place in the stable order: counters, then gauges, then distributions
/// (histogram and summary), then anything else.
fn kind_rank(kind: &str) -> u8 {
    match kind {
        "counter" => 0,
        "gauge" => 1,
        "histogram" | "summary" => 2,
        _ => 3,
    }
}

/// The host exposition's order: families grouped by KIND — every counter, then every gauge,
/// then every histogram/summary (a distribution), then any other — and by name within a kind's
/// group; families that share a wire name and kind (normalization can give distinct raw names
/// the same wire name) write ONE header (the first with a help, else the first) over all their
/// samples; and each block's series by their labels (a histogram's `le`, a summary's
/// `quantile` set aside), duplicates and equal series kept in the order handed.
pub(crate) fn whole<'s, 'a>(snapshot: &'s Snapshot<'a>) -> Plan<'s, 'a> {
    let families = &snapshot.families;
    let mut ranked: Vec<usize> = Vec::with_capacity(families.len());
    ranked.extend(0..families.len());
    // Unstable over distinct indices with the index as the last key: the order a stable sort gives.
    ranked.sort_unstable_by(|&ia, &ib| {
        let (a, b) = (&families[ia], &families[ib]);
        kind_rank(a.kind)
            .cmp(&kind_rank(b.kind))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.kind.cmp(b.kind))
            .then(ia.cmp(&ib))
    });
    let mut blocks = Vec::with_capacity(ranked.len());
    let mut order = Vec::with_capacity(snapshot.samples.len());
    let mut keys: Vec<(&'s str, &'s str)> = Vec::new();
    let mut series: Vec<(Range<usize>, usize)> = Vec::new();
    let mut start = 0;
    while start < ranked.len() {
        let first = &families[ranked[start]];
        let mut end = start + 1;
        while end < ranked.len()
            && families[ranked[end]].name == first.name
            && families[ranked[end]].kind == first.kind
        {
            end += 1;
        }
        let group = &ranked[start..end];
        let header = group
            .iter()
            .copied()
            .find(|&f| families[f].help.is_some())
            .unwrap_or(group[0]);
        let from = order.len();
        for &f in group {
            order.extend(families[f].samples.clone());
        }
        // Only the kind that owns a label sets it aside: other kinds (and a user's own `quantile`
        // on a histogram, `le` on a summary) key on the full label set.
        let aside = match first.kind {
            "histogram" => Some("le"),
            "summary" => Some("quantile"),
            _ => None,
        };
        if order.len() - from > 1 {
            // Each sample's series key, gathered once into one reused arena, so the sort compares
            // plain slices rather than re-filtering both label lists on every comparison.
            keys.clear();
            series.clear();
            series.reserve(order.len() - from);
            keys.reserve(
                order[from..]
                    .iter()
                    .map(|&s| snapshot.samples[s].labels.len())
                    .sum(),
            );
            for &s in &order[from..] {
                let at = keys.len();
                keys.extend(
                    snapshot
                        .labels_of(&snapshot.samples[s])
                        .iter()
                        .filter(|(k, _)| Some(k.as_ref()) != aside)
                        .map(|(k, v)| (k.as_ref(), v.as_ref())),
                );
                series.push((at..keys.len(), s));
            }
            let cmp = |a: &(Range<usize>, usize), b: &(Range<usize>, usize)| {
                keys[a.0.clone()].cmp(&keys[b.0.clone()])
            };
            if !series.is_sorted_by(|a, b| cmp(a, b) != Ordering::Greater) {
                // Stable: equal series keep the order handed, as a map of series to samples did. The
                // block's sample indices ascend in the order handed (its families in index order, each
                // family's samples one ascending range), so the index as the last key makes the
                // unstable sort give exactly that order.
                series.sort_unstable_by(|a, b| cmp(a, b).then(a.1.cmp(&b.1)));
                for (slot, (_, s)) in order[from..].iter_mut().zip(&series) {
                    *slot = *s;
                }
            }
        }
        blocks.push(Block {
            header,
            samples: from..order.len(),
        });
        start = end;
    }
    Plan {
        snapshot,
        blocks,
        order,
        blank_line: true,
    }
}

/// The hook exposition's order: families by name, each family's samples in the order handed, no
/// blank line between families.
pub(crate) fn hooks<'s, 'a>(snapshot: &'s Snapshot<'a>) -> Plan<'s, 'a> {
    let families = &snapshot.families;
    let mut ranked: Vec<usize> = Vec::with_capacity(families.len());
    ranked.extend(0..families.len());
    // Unstable over distinct indices with the index as the last key: the order a stable sort gives.
    ranked.sort_unstable_by(|&a, &b| families[a].name.cmp(&families[b].name).then(a.cmp(&b)));
    let mut order = Vec::with_capacity(snapshot.samples.len());
    order.extend(0..snapshot.samples.len());
    let mut blocks = Vec::with_capacity(ranked.len());
    blocks.extend(ranked.into_iter().map(|f| Block {
        header: f,
        samples: families[f].samples.clone(),
    }));
    Plan {
        snapshot,
        blocks,
        order,
        blank_line: false,
    }
}

impl Plan<'_, '_> {
    /// The rendering into `out`: per block `# HELP` (when present), `# TYPE`, the samples, and a
    /// blank line when the exposition closes families with one.
    pub(crate) fn write(&self, out: &mut impl Sink) {
        let snap = self.snapshot;
        for block in &self.blocks {
            let f = &snap.families[block.header];
            if let Some(help) = &f.help {
                out.put("# HELP ");
                out.put(&f.name);
                out.put(" ");
                out.put(help);
                out.put("\n");
            }
            out.put("# TYPE ");
            out.put(&f.name);
            out.put(" ");
            out.put(f.kind);
            out.put("\n");
            for &s in &self.order[block.samples.clone()] {
                let s = &snap.samples[s];
                out.put(&s.name);
                let labels = snap.labels_of(s);
                if !labels.is_empty() {
                    out.put("{");
                    for (i, (k, v)) in labels.iter().enumerate() {
                        if i > 0 {
                            out.put(",");
                        }
                        out.put(k);
                        out.put("=\"");
                        out.put(v);
                        out.put("\"");
                    }
                    out.put("}");
                }
                out.put(" ");
                out.put(&s.value);
                out.put("\n");
            }
            if self.blank_line {
                out.put("\n");
            }
        }
    }

    /// The rendering's exact size in bytes: what [`Self::write`] writes, counted per line rather
    /// than per piece (held to it by the exactly-sized buffers every rendering asserts).
    pub(crate) fn len(&self) -> usize {
        let snap = self.snapshot;
        let mut n = Count(0);
        for block in &self.blocks {
            let f = &snap.families[block.header];
            if let Some(help) = &f.help {
                // `# HELP ` name ` ` help `\n`
                n.add(9);
                n.add(f.name.len());
                n.add(help.len());
            }
            // `# TYPE ` name ` ` kind `\n`
            n.add(9);
            n.add(f.name.len());
            n.add(f.kind.len());
            for &s in &self.order[block.samples.clone()] {
                let s = &snap.samples[s];
                // name ` ` value `\n`
                n.add(2);
                n.add(s.name.len());
                n.add(s.value.len());
                let labels = snap.labels_of(s);
                if !labels.is_empty() {
                    // `{` `}`, a `,` between labels, and per label k `=\"` v `\"`
                    n.add(1 + labels.len());
                    for (k, v) in labels {
                        n.add(3);
                        n.add(k.len());
                        n.add(v.len());
                    }
                }
            }
            if self.blank_line {
                n.add(1);
            }
        }
        n.0
    }
}
