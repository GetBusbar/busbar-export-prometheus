// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Shared test model and snapshot record builder for `reference_render` and scrape tests.

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MetricSample {
    pub name: String,
    pub labels: Vec<(String, String)>,
    pub bound: Option<(String, String)>,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MetricFamily {
    pub name: String,
    pub kind: String,
    pub help: Option<String>,
    pub samples: Vec<MetricSample>,
}

pub(crate) struct Family<'a> {
    pub kind: u32,
    pub name: &'a [u8],
    pub help: Option<&'a [u8]>,
    pub samples: Vec<Sample<'a>>,
}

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

pub(crate) fn value<'a>(value: f64, labels: &[(&'a str, &'a str)]) -> Sample<'a> {
    part(
        busbar_plugin_sdk::export::SAMPLE_VALUE,
        value,
        f64::NAN,
        labels,
    )
}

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

pub(crate) fn render(
    scope: u32,
    families: &[Family<'_>],
) -> Result<busbar_plugin_sdk::secure::SecureVec, busbar_plugin_sdk::typed::Fail> {
    use busbar_plugin_sdk::export::{SCOPE_HOOKS, SCOPE_METRICS};
    use busbar_plugin_sdk::typed::export::{Scope, Snapshot};
    let scope = match scope {
        SCOPE_METRICS => Scope::METRICS,
        SCOPE_HOOKS => Scope::HOOKS,
        _ => return Ok(busbar_plugin_sdk::secure::SecureVec::new()),
    };
    let snapshot = records(families);
    crate::snapshot::render(scope, Snapshot::new(snapshot.as_bytes()))
}

pub(crate) fn scrape(scope: u32, families: &[Family<'_>]) -> String {
    let body = render(scope, families).expect("renders");
    String::from_utf8(body.as_slice().to_vec()).expect("the exposition is text")
}
