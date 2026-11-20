// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Owned reference renderer used by `scrape_tests` to cross-check `crate::exposition`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::encoding_tests::{escaped, sanitized};
use crate::testmodel::{MetricFamily, MetricSample};

fn write_family<'a>(
    out: &mut String,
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
        let labels: Vec<_> = s.labels.iter().chain(&s.bound).collect();
        if !labels.is_empty() {
            out.push('{');
            for (i, (k, v)) in labels.into_iter().enumerate() {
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

fn encode(families: &[MetricFamily]) -> Vec<MetricFamily> {
    families
        .iter()
        .map(|family| MetricFamily {
            name: sanitized(&family.name, true),
            kind: family.kind.clone(),
            help: family.help.as_deref().map(|s| escaped(s, false)),
            samples: family
                .samples
                .iter()
                .map(|sample| MetricSample {
                    name: sanitized(&sample.name, true),
                    labels: sample
                        .labels
                        .iter()
                        .map(|(key, value)| (sanitized(key, false), escaped(value, true)))
                        .collect(),
                    bound: sample.bound.clone(),
                    value: sample.value.clone(),
                })
                .collect(),
        })
        .collect()
}

fn aside(kind: &str) -> Option<&'static str> {
    match kind {
        "histogram" => Some("le"),
        "summary" => Some("quantile"),
        _ => None,
    }
}

fn valid(families: &[MetricFamily]) -> bool {
    let mut kinds: BTreeMap<&str, &str> = BTreeMap::new();
    for f in families {
        if f.name.is_empty() || *kinds.entry(&f.name).or_insert(&f.kind) != f.kind {
            return false;
        }
        for s in &f.samples {
            let suffix = &s.name[f.name.len()..];
            let bound = s.bound.is_some();
            let holds = match f.kind.as_str() {
                "histogram" => {
                    matches!(suffix, "_bucket" | "_sum" | "_count")
                        && bound == (suffix == "_bucket")
                }
                "summary" => matches!(suffix, "" | "_sum" | "_count") && bound == suffix.is_empty(),
                _ => suffix.is_empty() && !bound,
            };
            let mut keys = BTreeSet::new();
            let keyed = s
                .labels
                .iter()
                .chain(&s.bound)
                .all(|(k, _)| !k.is_empty() && keys.insert(k.as_str()));
            let reserved = s
                .labels
                .iter()
                .any(|(k, _)| Some(k.as_str()) == aside(&f.kind) || k == "__name__");
            if !holds || !keyed || reserved {
                return false;
            }
        }
    }
    let mut wire_seen: BTreeSet<(&str, Vec<(&str, &str)>)> = BTreeSet::new();
    for f in families {
        for s in &f.samples {
            let mut key: Vec<(&str, &str)> = s
                .labels
                .iter()
                .chain(&s.bound)
                .filter(|(_, v)| !v.is_empty())
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            key.sort();
            if !wire_seen.insert((s.name.as_str(), key)) {
                return false;
            }
        }
    }
    let mut blocks: BTreeMap<&str, Vec<&MetricFamily>> = BTreeMap::new();
    for f in families {
        blocks.entry(&f.name).or_default().push(f);
    }
    blocks.into_iter().all(|(name, group)| {
        let fkind = group[0].kind.as_str();
        let mut series: BTreeMap<Vec<(&str, &str)>, Vec<&MetricSample>> = BTreeMap::new();
        for s in group.iter().flat_map(|f| &f.samples) {
            let mut key: Vec<(&str, &str)> = s
                .labels
                .iter()
                .filter(|(_, v)| !v.is_empty())
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            key.sort();
            series.entry(key).or_default().push(s);
        }
        series.values().all(|samples| whole(fkind, name, samples))
    })
}

fn whole(fkind: &str, name: &str, samples: &[&MetricSample]) -> bool {
    let number = |s: &str| s.parse::<f64>().expect("a spelled number");
    let (mut value, mut sum, mut count) = (false, false, None);
    let (mut buckets, mut quantiles) = (Vec::new(), Vec::new());
    for s in samples {
        let v = number(&s.value);
        let twice = match (&s.name[name.len()..], &s.bound) {
            ("_bucket", Some((_, b))) => {
                buckets.push((number(b), v));
                false
            }
            (_, Some((_, q))) => {
                quantiles.push(number(q));
                false
            }
            ("_sum", None) => std::mem::replace(&mut sum, true),
            ("_count", None) => count.replace(v).is_some(),
            _ => std::mem::replace(&mut value, true),
        };
        if twice {
            return false;
        }
    }
    let ascending = |xs: &[f64]| xs.windows(2).all(|w| w[0] < w[1]);
    let bounds: Vec<f64> = buckets.iter().map(|b| b.0).collect();
    let values: Vec<f64> = buckets.iter().map(|b| b.1).collect();
    let count_ok = match (fkind, count) {
        ("histogram", Some(c)) => c.is_finite() && c >= 0.0,
        ("summary", Some(c)) => {
            c.is_finite() && c >= 0.0 && c.fract() == 0.0 && c < 18_446_744_073_709_551_616.0
        }
        _ => true,
    };
    let hist_closed = if fkind == "histogram" {
        buckets
            .last()
            .is_some_and(|&(b, all)| b == f64::INFINITY && count == Some(all))
    } else {
        true
    };
    buckets
        .iter()
        .all(|(b, v)| !b.is_nan() && v.is_finite() && *v >= 0.0)
        && ascending(&bounds[..])
        && values.windows(2).all(|w| w[0] <= w[1])
        && quantiles.iter().all(|q| (0.0..=1.0).contains(q))
        && ascending(&quantiles[..])
        && count_ok
        && hist_closed
}

pub(crate) fn render_hooks_owned(families: &[MetricFamily]) -> Option<String> {
    let families = encode(families);
    if !valid(&families) {
        return None;
    }
    let mut ordered: Vec<&MetricFamily> = families.iter().collect();
    ordered.sort_by(|a, b| a.name.cmp(&b.name));
    let mut out = String::new();
    for group in ordered.chunk_by(|a, b| a.name == b.name) {
        let header = group
            .iter()
            .copied()
            .find(|f| f.help.is_some())
            .unwrap_or(group[0]);
        write_family(
            &mut out,
            header,
            group.iter().flat_map(|f| &f.samples),
            false,
        );
    }
    Some(out)
}

pub(crate) fn render_owned(families: &[MetricFamily]) -> Option<String> {
    let families = encode(families);
    if !valid(&families) {
        return None;
    }
    let mut out = String::new();
    let ordered = canonical_order(&families);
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
        let group = &ordered[start..end];
        let header = group
            .iter()
            .copied()
            .find(|f| f.help.is_some())
            .unwrap_or(first);
        let samples = group.iter().flat_map(|family| &family.samples);
        write_family(&mut out, header, ordered_series(samples), true);
        start = end;
    }
    Some(out)
}

fn kind_rank(kind: &str) -> u8 {
    match kind {
        "counter" => 0,
        "gauge" => 1,
        "histogram" | "summary" => 2,
        _ => 3,
    }
}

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

fn ordered_series<'a>(
    samples: impl Iterator<Item = &'a MetricSample>,
) -> impl Iterator<Item = &'a MetricSample> {
    let mut series: BTreeMap<Vec<(&str, &str)>, Vec<&MetricSample>> = BTreeMap::new();
    for sample in samples {
        let mut key: Vec<(&str, &str)> = sample
            .labels
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        key.sort();
        series.entry(key).or_default().push(sample);
    }
    series.into_values().flatten()
}
