// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE REFERENCE RENDERER (tests only): the exposition as the sink rendered it before the
//! borrowed-view engine (`crate::exposition`) — every text copied and encoded up front, families
//! ordered by reference, each family's series grouped through a map of label sets. The engine is
//! held byte-for-byte to it by `crate::exposition_tests`.

use crate::encoding;
use busbar_contract::abi::sdk::{MetricFamily, MetricSample};
use busbar_contract::secure::SecureString;
use std::fmt::Write as _;

/// Reserve the complete rendering before copying any private label. String growth must never
/// release a prior unwiped allocation. All additions are checked before an output owner exists.
pub(crate) fn render_buffer(families: &[MetricFamily], blank_line: bool) -> SecureString {
    let mut bytes = 0usize;
    let mut add = |n: usize| {
        bytes = bytes
            .checked_add(n)
            .expect("metric rendering size overflow")
    };
    for f in families {
        add(9);
        add(f.name.len());
        add(f.kind.len());
        if let Some(help) = &f.help {
            add(9);
            add(f.name.len());
            add(help.len());
        }
        for s in &f.samples {
            add(s.name.len());
            add(2);
            add(s.value.len());
            if !s.labels.is_empty() {
                add(2);
                add(s.labels.len() - 1);
                for (k, v) in &s.labels {
                    add(k.len());
                    add(v.len());
                    add(3);
                }
            }
        }
        if blank_line {
            add(1);
        }
    }
    SecureString::with_capacity(bytes)
}

/// One family in the Prometheus TEXT exposition format: `# HELP` (when present), `# TYPE`, the
/// `samples` as handed, and a blank line when `blank_line` (the host exposition closes each family
/// with one; the hook exposition does not). Every label value and number is written as the snapshot
/// carries it.
pub(crate) fn write_family<'a>(
    out: &mut SecureString,
    f: &MetricFamily,
    samples: impl Iterator<Item = &'a MetricSample>,
    blank_line: bool,
) {
    if let Some(help) = &f.help {
        let _ = writeln!(out, "# HELP {} {help}", f.name);
    }
    let _ = writeln!(out, "# TYPE {} {}", f.name, f.kind);
    for s in samples {
        out.push_str(&s.name);
        if !s.labels.is_empty() {
            out.push('{');
            for (i, (k, v)) in s.labels.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{k}=\"{v}\"");
            }
            out.push('}');
        }
        let _ = writeln!(out, " {}", s.value);
    }
    if blank_line {
        out.push('\n');
    }
}

pub(crate) fn render_hooks_owned(families: &[MetricFamily]) -> SecureString {
    let encoded = encoding::encode(families, false);
    let families = &encoded.0;
    let mut ordered: Vec<&MetricFamily> = families.iter().collect();
    ordered.sort_by(|a, b| a.name.cmp(&b.name));
    let mut out = render_buffer(families, false);
    for f in ordered {
        write_family(&mut out, f, f.samples.iter(), false);
    }
    out
}

pub(crate) fn render_owned(families: &[MetricFamily]) -> SecureString {
    let encoded = encoding::encode(families, true);
    let families = &encoded.0;
    let mut out = render_buffer(families, true);
    let ordered = canonical_order(families);
    let mut start = 0;
    while start < ordered.len() {
        let first = ordered[start];
        let mut end = start + 1;
        while end < ordered.len()
            && ordered[end].name == first.name
            && ordered[end].kind == first.kind
        {
            end += 1;
        }
        // Normalization can give distinct raw names the same wire name. Keep
        // every sample and emit the family header once, as the recorder did
        // before normalization moved into this exporter.
        let group = &ordered[start..end];
        let header = group
            .iter()
            .copied()
            .find(|f| f.help.is_some())
            .unwrap_or(first);
        let samples = group.iter().flat_map(|family| &family.samples);
        write_family(&mut out, header, ordered_series(&first.kind, samples), true);
        start = end;
    }
    out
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

/// The snapshot in a STABLE order: families grouped by KIND — every counter, then every gauge,
/// then every histogram/summary (a distribution) — and by name within a kind's group.
fn canonical_order(families: &[MetricFamily]) -> Vec<&MetricFamily> {
    let mut out: Vec<&MetricFamily> = families.iter().collect();
    out.sort_by(|a, b| {
        kind_rank(&a.kind)
            .cmp(&kind_rank(&b.kind))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.kind.cmp(&b.kind))
    });
    out
}

/// Samples from one wire family in stable series order, preserving duplicates.
fn ordered_series<'a>(
    kind: &str,
    samples: impl Iterator<Item = &'a MetricSample>,
) -> impl Iterator<Item = &'a MetricSample> {
    let mut series: std::collections::BTreeMap<Vec<(&str, &str)>, Vec<&MetricSample>> =
        std::collections::BTreeMap::new();
    // Only the kind that owns a label sets it aside: other kinds (and a user's own `quantile` on a
    // histogram, `le` on a summary) key on the full label set.
    let aside = match kind {
        "histogram" => Some("le"),
        "summary" => Some("quantile"),
        _ => None,
    };
    for sample in samples {
        let key = sample
            .labels
            .iter()
            .filter(|(k, _)| Some(k.as_str()) != aside)
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        series.entry(key).or_default().push(sample);
    }
    series.into_values().flatten()
}
