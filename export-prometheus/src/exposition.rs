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
///
/// The orders both expositions render in are kept as the snapshot is filled, each entry placed
/// where it belongs as it arrives (after every equal one, so equal entries keep the order
/// handed), never sorted when rendering: the families in each exposition's order, and each
/// family's samples in the order of their series.
pub(crate) struct Snapshot<'a> {
    names: bool,
    families: Vec<Family<'a>>,
    samples: Vec<Sample<'a>>,
    labels: Vec<(Cow<'a, str>, Cow<'a, str>)>,
    /// The families in the host exposition's order ([`whole`]): by kind, name, then kind word.
    by_kind: Vec<usize>,
    /// The families in the hook exposition's order ([`hooks`]): by name.
    by_name: Vec<usize>,
    /// Laid out like `samples`: over each family's range, that family's samples by series.
    series: Vec<usize>,
    /// How many samples are placed in `series`: a sample is placed when its value is set (its
    /// labels, its series, are then complete), or at the latest when the next sample or family
    /// opens.
    placed: usize,
    /// The host exposition's blocks ([`whole`]), each over a range of `order`: the view's own
    /// buffers, cleared and refilled by each plan, reserved on the first.
    blocks: Vec<Block>,
    /// The samples of `blocks`, block by block, each block's in its series order.
    order: Vec<usize>,
    /// The scratch [`whole`] merges a block's families' samples in, reused across blocks.
    merged: Vec<usize>,
}

/// Wipe a text this view copied; a borrowed text stays its owner's to wipe.
fn wipe(text: &mut Cow<'_, str>) {
    crate::custody::cow(text);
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
            by_kind: Vec::with_capacity(families),
            by_name: Vec::with_capacity(families),
            series: Vec::with_capacity(samples),
            placed: 0,
            blocks: Vec::new(),
            order: Vec::new(),
            merged: Vec::new(),
        }
    }

    /// Open the next family; the samples added after it are its own.
    pub(crate) fn family(&mut self, raw: Cow<'a, str>, kind: &'a str, help: Option<Cow<'a, str>>) {
        self.place();
        let at = self.samples.len();
        let name = name(raw, self.names, true);
        let index = self.families.len();
        // After every family that orders before it or equal to it: equal families keep the order
        // handed.
        let fams = &self.families;
        let rank = kind_rank(kind);
        let kind_at = self.by_kind.partition_point(|&f| {
            let f = &fams[f];
            kind_rank(f.kind)
                .cmp(&rank)
                .then_with(|| f.name.as_ref().cmp(name.as_ref()))
                .then_with(|| f.kind.cmp(kind))
                != Ordering::Greater
        });
        let name_at = self
            .by_name
            .partition_point(|&f| fams[f].name.as_ref() <= name.as_ref());
        self.by_kind.insert(kind_at, index);
        self.by_name.insert(name_at, index);
        self.families.push(Family {
            name,
            kind,
            help: help.map(|h| text(h, false)),
            samples: at..at,
        });
    }

    /// How samples `a` and `b` of a family of `kind` order by their series: their labels, the one
    /// the kind sets aside ([`aside`]) left out.
    fn series_cmp(&self, a: usize, b: usize, kind: &str) -> Ordering {
        let aside = aside(kind);
        let series = |s: usize| {
            self.labels_of(&self.samples[s])
                .iter()
                .filter(move |(k, _)| Some(k.as_ref()) != aside)
                .map(|(k, v)| (k.as_ref(), v.as_ref()))
        };
        series(a).cmp(series(b))
    }

    /// Place every sample not yet placed among its family's samples, after every one whose series
    /// orders before it or equal to it: equal series keep the order handed.
    fn place(&mut self) {
        while self.placed < self.samples.len() {
            let s = self.placed;
            let at = match self.families.last() {
                Some(f) if f.samples.contains(&s) => {
                    let start = f.samples.start;
                    start
                        + self.series[start..s].partition_point(|&o| {
                            self.series_cmp(o, s, f.kind) != Ordering::Greater
                        })
                }
                // A sample before any family is no family's: it keeps its place, and is never
                // rendered.
                _ => s,
            };
            self.series.push(s);
            self.series[at..].rotate_right(1);
            self.placed += 1;
        }
    }

    /// Open the next sample of the last family (its value is set by [`Self::value`]).
    pub(crate) fn sample(&mut self, raw: Cow<'a, str>) {
        self.place();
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

    /// The last sample's value, as written; its labels are then complete, and it is placed among
    /// its family's samples by its series.
    pub(crate) fn value(&mut self, value: Cow<'a, str>) {
        if let Some(s) = self.samples.last_mut() {
            let mut old = std::mem::replace(&mut s.value, value);
            wipe(&mut old);
        }
        self.place();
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

impl Sink for busbar_contract::secure::SecureString {
    fn put(&mut self, s: &str) {
        self.push_str(s);
    }
}

impl Sink for busbar_contract::abi::sdk::HostBuf<'_, u8> {
    fn put(&mut self, s: &str) {
        self.extend(s.as_bytes());
    }
}

/// One family block of the host exposition: the family whose header it writes, and its samples,
/// as a range of [`Snapshot::order`].
struct Block {
    header: usize,
    samples: Range<usize>,
}

/// A block's samples, in the order the exposition writes them: the hook exposition's as handed
/// (a family's own range), the host exposition's as [`whole`] ordered them.
enum Rows<'s> {
    Handed(Range<usize>),
    Ordered(std::slice::Iter<'s, usize>),
}

impl Iterator for Rows<'_> {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        match self {
            Self::Handed(range) => range.next(),
            Self::Ordered(order) => order.next().copied(),
        }
    }
}

impl<'a> Snapshot<'a> {
    /// Every block of the exposition in order, handed to `each` with its header family and its
    /// samples: the host exposition's ([`whole`]) from the view's plan buffers, the hook
    /// exposition's ([`hooks`]) straight off the name order.
    fn each_block<'s>(&'s self, whole: bool, mut each: impl FnMut(&'s Family<'a>, Rows<'s>)) {
        if whole {
            for block in &self.blocks {
                each(
                    &self.families[block.header],
                    Rows::Ordered(self.order[block.samples.clone()].iter()),
                );
            }
        } else {
            for &f in &self.by_name {
                let family = &self.families[f];
                each(family, Rows::Handed(family.samples.clone()));
            }
        }
    }
}

/// The rendering's stable order over a [`Snapshot`]: the host exposition's (its blocks laid out in
/// the view's own buffers) or the hook exposition's.
pub(crate) struct Plan<'s, 'a> {
    snapshot: &'s Snapshot<'a>,
    /// The host exposition ([`whole`]): its blocks, and a blank line closing each.
    whole: bool,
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

/// The label a family's kind sets aside from its series: a histogram's `le`, a summary's
/// `quantile`. Other kinds (and a user's own `quantile` on a histogram, `le` on a summary) key
/// on the full label set.
fn aside(kind: &str) -> Option<&'static str> {
    match kind {
        "histogram" => Some("le"),
        "summary" => Some("quantile"),
        _ => None,
    }
}

/// The host exposition's order: families grouped by KIND — every counter, then every gauge,
/// then every histogram/summary (a distribution), then any other — and by name within a kind's
/// group; families that share a wire name and kind (normalization can give distinct raw names
/// the same wire name) write ONE header (the first with a help, else the first) over all their
/// samples; and each block's series by their labels (a histogram's `le`, a summary's
/// `quantile` set aside), duplicates and equal series kept in the order handed.
///
/// Both orders were kept as the snapshot filled ([`Snapshot`]): the families are read in it, and
/// a block's families' samples, each family's already in series order, are merged. The blocks and
/// their order are laid out in the view's own buffers, cleared first.
pub(crate) fn whole<'s, 'a>(snapshot: &'s mut Snapshot<'a>) -> Plan<'s, 'a> {
    debug_assert_eq!(
        snapshot.placed,
        snapshot.samples.len(),
        "every sample placed"
    );
    let mut blocks = std::mem::take(&mut snapshot.blocks);
    let mut order = std::mem::take(&mut snapshot.order);
    let mut merged = std::mem::take(&mut snapshot.merged);
    blocks.clear();
    order.clear();
    blocks.reserve(snapshot.by_kind.len());
    order.reserve(snapshot.samples.len());
    let view: &Snapshot<'a> = snapshot;
    let families = &view.families;
    let ranked = &view.by_kind;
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
            let run = &view.series[families[f].samples.clone()];
            if order.len() == from {
                order.extend_from_slice(run);
                continue;
            }
            // The group's families are in the order handed, so every sample already merged was
            // handed before this family's: on an equal series it goes first.
            merged.clear();
            merged.reserve(order.len() - from + run.len());
            let (mut i, mut j) = (from, 0);
            while i < order.len() && j < run.len() {
                if view.series_cmp(run[j], order[i], first.kind) == Ordering::Less {
                    merged.push(run[j]);
                    j += 1;
                } else {
                    merged.push(order[i]);
                    i += 1;
                }
            }
            merged.extend_from_slice(&order[i..]);
            merged.extend_from_slice(&run[j..]);
            order.truncate(from);
            order.extend_from_slice(&merged);
        }
        blocks.push(Block {
            header,
            samples: from..order.len(),
        });
        start = end;
    }
    snapshot.blocks = blocks;
    snapshot.order = order;
    snapshot.merged = merged;
    Plan {
        snapshot,
        whole: true,
    }
}

/// The hook exposition's order: families by name, each family's samples in the order handed, no
/// blank line between families. Both are the view's already: nothing is laid out.
pub(crate) fn hooks<'s, 'a>(snapshot: &'s mut Snapshot<'a>) -> Plan<'s, 'a> {
    Plan {
        snapshot,
        whole: false,
    }
}

impl Plan<'_, '_> {
    /// The rendering into `out`: per block `# HELP` (when present), `# TYPE`, the samples, and a
    /// blank line when the exposition closes families with one.
    pub(crate) fn write(&self, out: &mut impl Sink) {
        let snap = self.snapshot;
        let blank_line = self.whole;
        snap.each_block(self.whole, |f, rows| {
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
            for s in rows {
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
            if blank_line {
                out.put("\n");
            }
        });
    }

    /// The rendering's exact size in bytes: what [`Self::write`] writes, counted per line rather
    /// than per piece (held to it by the exactly-sized buffers every rendering asserts).
    pub(crate) fn len(&self) -> usize {
        let snap = self.snapshot;
        let blank_line = self.whole;
        let mut n = Count(0);
        snap.each_block(self.whole, |f, rows| {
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
            for s in rows {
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
            if blank_line {
                n.add(1);
            }
        });
        n.0
    }
}
