// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The borrowed-view exposition engine (`crate::exposition`) against the reference renderer
//! (`crate::reference_render`, the copy-everything renderer it replaced): byte-for-byte equal
//! output for the host and the hook exposition, over hand-picked edge cases and a generated sweep,
//! and the rendering reserved at exactly its size.

use crate::reference_render;
use busbar_contract::abi::sdk::{MetricFamily, MetricSample};

fn sample(name: &str, labels: &[(&str, &str)], value: &str) -> MetricSample {
    MetricSample {
        name: name.into(),
        labels: labels
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect(),
        value: value.into(),
    }
}

fn family(name: &str, kind: &str, help: Option<&str>, samples: Vec<MetricSample>) -> MetricFamily {
    MetricFamily {
        name: name.into(),
        kind: kind.into(),
        help: help.map(Into::into),
        samples,
    }
}

/// Both expositions of `families` equal the reference renderer's, each rendered into a buffer of
/// exactly its own size.
fn same(families: &[MetricFamily]) {
    let whole = crate::render_owned(families);
    let reference = reference_render::render_owned(families);
    assert_eq!(
        &*whole, &*reference,
        "host exposition differs for {families:?}"
    );
    assert_eq!(
        whole.capacity(),
        whole.len(),
        "host exposition not exactly sized"
    );
    let hooks = crate::render_hooks_owned(families);
    let reference = reference_render::render_hooks_owned(families);
    assert_eq!(
        &*hooks, &*reference,
        "hook exposition differs for {families:?}"
    );
    assert_eq!(
        hooks.capacity(),
        hooks.len(),
        "hook exposition not exactly sized"
    );
}

#[test]
fn edge_cases_render_as_the_reference_renders_them() {
    same(&[]);
    same(&[family("empty", "counter", None, vec![])]);
    // Names normalization changes (and leaves alone), escapes in help and label values.
    same(&[
        family(
            "9bad-name.x",
            "gauge",
            Some("line\nbreak \\ and \"quotes\""),
            vec![sample(
                "9bad-name.x",
                &[("bad key", "v\"q\\\nz"), ("ok:colon", "é"), ("_ok", "")],
                "1",
            )],
        ),
        family(
            "ünï:cödé",
            "counter",
            None,
            vec![sample("ünï:cödé", &[], "+Inf")],
        ),
    ]);
    // Distinct raw names that normalize to one wire name: one header (the first with a help),
    // every sample, series ordered across both.
    same(&[
        family(
            "a.b",
            "counter",
            None,
            vec![sample("a.b", &[("x", "2")], "1")],
        ),
        family(
            "a-b",
            "counter",
            Some("second"),
            vec![sample("a-b", &[("x", "1")], "2")],
        ),
        family(
            "a_b",
            "gauge",
            Some("other kind"),
            vec![sample("a_b", &[], "3")],
        ),
    ]);
    // Histogram `le` and summary `quantile` set aside; a user's own `quantile` on a histogram is
    // not; duplicates and equal series kept in the order handed.
    same(&[
        family(
            "h",
            "histogram",
            Some("h"),
            vec![
                sample("h_bucket", &[("p", "b"), ("le", "1")], "1"),
                sample("h_bucket", &[("p", "a"), ("le", "+Inf")], "2"),
                sample("h_bucket", &[("p", "a"), ("le", "1")], "3"),
                sample("h_sum", &[("p", "a")], "4"),
                sample("h_bucket", &[("quantile", "z"), ("le", "1")], "5"),
                sample("h_bucket", &[("p", "a"), ("le", "1")], "dup"),
            ],
        ),
        family(
            "s",
            "summary",
            None,
            vec![
                sample("s", &[("p", "b"), ("quantile", "0.5")], "1"),
                sample("s", &[("p", "a"), ("quantile", "0.9")], "2"),
                sample("s", &[("le", "x"), ("quantile", "0.5")], "3"),
                sample("s_count", &[("p", "a")], "4"),
            ],
        ),
        family(
            "u",
            "untyped",
            None,
            vec![
                sample("u", &[("b", "1")], "1"),
                sample("u", &[("a", "1")], "2"),
            ],
        ),
        family("w", "weird", None, vec![sample("w", &[], "1")]),
    ]);
    // Label-set prefixes order before their extensions, as a Vec key did.
    same(&[family(
        "p",
        "gauge",
        None,
        vec![
            sample("p", &[("a", "1"), ("b", "1")], "1"),
            sample("p", &[("a", "1")], "2"),
            sample("p", &[], "3"),
        ],
    )]);
}

/// A small deterministic generator (no new dependency).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as usize) % n
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.next(from.len())]
    }
}

#[test]
fn a_generated_sweep_renders_as_the_reference_renders_it() {
    const NAMES: &[&str] = &[
        "a", "b", "a.b", "a_b", "a-b", "9z", "z:1", "é", "c_total", "",
    ];
    const KINDS: &[&str] = &["counter", "gauge", "histogram", "summary", "untyped", "x"];
    const KEYS: &[&str] = &["le", "quantile", "pool", "code", "a b", "_", "k9", "é"];
    const VALUES: &[&str] = &["", "1", "a\"b", "c\\d", "e\nf", "ü", "0.5", "+Inf"];
    const HELPS: &[&str] = &["plain", "two\nlines", "back\\slash", "\"quoted\"", ""];
    let mut rng = Lcg(0x5eed);
    for _ in 0..600 {
        let families = (0..rng.next(6))
            .map(|_| {
                let name = rng.pick(NAMES);
                let kind = rng.pick(KINDS);
                let help = (rng.next(3) != 0).then(|| rng.pick(HELPS));
                let samples = (0..rng.next(7))
                    .map(|_| {
                        let labels: Vec<(&str, &str)> = (0..rng.next(4))
                            .map(|_| (rng.pick(KEYS), rng.pick(VALUES)))
                            .collect();
                        let sname = if rng.next(2) == 0 {
                            name
                        } else {
                            rng.pick(NAMES)
                        };
                        sample(sname, &labels, rng.pick(VALUES))
                    })
                    .collect();
                family(name, kind, help, samples)
            })
            .collect::<Vec<_>>();
        same(&families);
    }
}
