// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The tests' own text model of a snapshot: one owned family per `# TYPE` block, every sample name and
//! value as the exposition spells it. The reference renderer (`reference_render`, the copy-everything
//! renderer the borrowed-view engine replaced) and the engine's tests are written over it; `snapshot`
//! (the records core builds) is what reaches the engine in production.

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MetricSample {
    pub name: String,
    pub labels: Vec<(String, String)>,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MetricFamily {
    pub name: String,
    pub kind: String,
    pub help: Option<String>,
    pub samples: Vec<MetricSample>,
}

/// One family as core hands it to `render`: its `FAMILY_*` kind, its raw name and help, its samples.
pub(crate) struct Family<'a> {
    pub kind: u32,
    pub name: &'a [u8],
    pub help: Option<&'a [u8]>,
    pub samples: Vec<Sample<'a>>,
}

/// One sample as core hands it: its `SAMPLE_*` role, its value, its bound (a bucket's `le`, a quantile's
/// `q`), its labels.
pub(crate) struct Sample<'a> {
    pub role: u32,
    pub value: f64,
    pub bound: f64,
    pub labels: Vec<(&'a str, &'a [u8])>,
}

pub(crate) fn family<'a>(
    kind: u32,
    name: &'a str,
    help: Option<&'a str>,
    samples: Vec<Sample<'a>>,
) -> Family<'a> {
    Family {
        kind,
        name: name.as_bytes(),
        help: help.map(str::as_bytes),
        samples,
    }
}

/// A sample of `role` with its bound.
pub(crate) fn part<'a>(
    role: u32,
    value: f64,
    bound: f64,
    labels: &[(&'a str, &'a str)],
) -> Sample<'a> {
    Sample {
        role,
        value,
        bound,
        labels: labels.iter().map(|(k, v)| (*k, v.as_bytes())).collect(),
    }
}

/// A plain value sample.
pub(crate) fn value<'a>(value: f64, labels: &[(&'a str, &'a str)]) -> Sample<'a> {
    part(
        busbar_plugin_sdk::export::SAMPLE_VALUE,
        value,
        f64::NAN,
        labels,
    )
}

/// The snapshot records of `families` (IF §8.5), laid out as core's encoder writes them: per family
/// M_NAME, M_HELP when there is one, then one M_SAMPLE per sample with its M_LABEL pairs.
pub(crate) fn records(families: &[Family<'_>]) -> busbar_plugin_sdk::records::Reply {
    use busbar_plugin_sdk::export::{tag, FamilyRec, SampleRec};
    use busbar_plugin_sdk::records::{Reply, Writer};
    let mut out = Reply::new();
    for f in families {
        let mut tail = Reply::new();
        tail.put(tag::M_NAME, f.name).unwrap();
        if let Some(help) = f.help {
            tail.put(tag::M_HELP, help).unwrap();
        }
        for s in &f.samples {
            let mut labels = Reply::new();
            for (k, v) in &s.labels {
                labels.put_pair(tag::M_LABEL, k, v).unwrap();
            }
            let rec = SampleRec {
                value: s.value,
                bound: s.bound,
                ts_ms: 0,
                role: s.role,
                _r: 0,
            };
            tail.put_pod_tail(tag::M_SAMPLE, &rec, labels.as_bytes())
                .unwrap();
        }
        let rec = FamilyRec {
            kind: f.kind,
            _r: 0,
        };
        out.put_pod_tail(tag::M_FAMILY, &rec, tail.as_bytes())
            .unwrap();
    }
    out
}

/// The exposition of `families` for `scope`: the model fed straight to the exposition engine, the view the
/// plugin's `snapshot::render` builds from the records core lends (that decode is held by the wire golden).
pub(crate) fn render(
    scope: u32,
    families: &[Family<'_>],
) -> Result<busbar_plugin_sdk::secure::SecureVec, busbar_plugin_sdk::typed::Fail> {
    use busbar_plugin_sdk::export::{
        FAMILY_COUNTER, FAMILY_GAUGE, FAMILY_HISTOGRAM, FAMILY_SUMMARY, SAMPLE_BUCKET,
        SAMPLE_COUNT, SAMPLE_QUANTILE, SAMPLE_SUM, SCOPE_HOOKS, SCOPE_METRICS,
    };
    use busbar_plugin_sdk::typed::export::FamilyKind;
    let whole = match scope {
        SCOPE_METRICS => true,
        SCOPE_HOOKS => false,
        _ => return Ok(busbar_plugin_sdk::secure::SecureVec::new()),
    };
    let samples = families.iter().map(|f| f.samples.len()).sum();
    let labels = families
        .iter()
        .flat_map(|f| &f.samples)
        .map(|s| s.labels.len() + usize::from(matches!(s.role, SAMPLE_BUCKET | SAMPLE_QUANTILE)))
        .sum();
    let mut view =
        crate::exposition::Snapshot::with_capacity(whole, families.len(), samples, labels);
    for f in families {
        for s in &f.samples {
            let (suffix, bound) = match s.role {
                SAMPLE_QUANTILE => ("", Some("quantile")),
                SAMPLE_BUCKET => ("_bucket", Some("le")),
                SAMPLE_SUM => ("_sum", None),
                SAMPLE_COUNT => ("_count", None),
                _ => ("", None),
            };
            for &(key, value) in &s.labels {
                view.label(key, value);
            }
            if let Some(key) = bound {
                view.bound(key, s.bound);
            }
            view.sample(suffix, s.value);
        }
        let kind = match f.kind {
            FAMILY_COUNTER => FamilyKind::Counter,
            FAMILY_GAUGE => FamilyKind::Gauge,
            FAMILY_HISTOGRAM => FamilyKind::Histogram,
            FAMILY_SUMMARY => FamilyKind::Summary,
            _ => FamilyKind::Untyped,
        };
        view.family(kind, f.name, f.help);
    }
    view.render(crate::MAX_OUT)
}

/// The exposition of `families` for `scope`, as text.
pub(crate) fn scrape(scope: u32, families: &[Family<'_>]) -> String {
    let body = render(scope, families).expect("renders");
    String::from_utf8(body.as_slice().to_vec()).expect("the exposition is text")
}
