// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! `render` over the records core builds (IF §8.5): what it refuses, and what it does with memory
//! (every copy of a private text wiped, a handful of blocks a scrape, no buffer for an answer that
//! cannot be given). The exposition's bytes are pinned in `crate::scrape_tests`.

use busbar_plugin_sdk::export::{
    tag, FamilyRec, SampleRec, FAMILY_COUNTER, FAMILY_GAUGE, FAMILY_HISTOGRAM, SAMPLE_BUCKET,
    SAMPLE_COUNT, SAMPLE_SUM, SAMPLE_VALUE, SCOPE_HOOKS, SCOPE_METRICS,
};
use busbar_plugin_sdk::fail::failed::F_LIMIT;
use busbar_plugin_sdk::fail::refused::R_INVALID;
use busbar_plugin_sdk::records::{Reply, Writer};

use crate::snapshot::render;
use crate::testmodel::{family, records, value, Family, Sample};

/// The refusal of `snapshot`: its code and its words.
fn refused(snapshot: &[u8]) -> (u32, String) {
    let Err(err) = render(SCOPE_METRICS, snapshot) else {
        panic!("the snapshot rendered")
    };
    (err.code(), err.text().to_string())
}

/// One family record of `kind` over `tail`, the nested records a test writes itself.
fn family_of(tail: &Reply) -> Reply {
    let mut snap = Reply::new();
    let rec = FamilyRec {
        kind: FAMILY_GAUGE,
        _r: 0,
    };
    snap.put_pod_tail(tag::M_FAMILY, &rec, tail.as_bytes())
        .unwrap();
    snap
}

#[test]
fn a_scope_this_sink_did_not_declare_answers_an_empty_body() {
    let body = render(9, Reply::new().as_bytes()).expect("an undeclared scope is not an error");
    assert!(body.as_slice().is_empty());
}

#[test]
fn a_snapshot_that_is_not_one_family_record_per_family_is_refused_invalid() {
    let mut stray = Reply::new();
    stray.put_text(tag::M_NAME, "stray").unwrap();
    assert_eq!(
        refused(stray.as_bytes()),
        (
            R_INVALID,
            "the metric snapshot holds a record that is not a family".to_string()
        )
    );

    let whole = records(&[family(FAMILY_GAUGE, "g", None, vec![value(1.0, &[])])]);
    let cut = &whole.as_bytes()[..whole.len() - 8];
    assert_eq!(refused(cut).0, R_INVALID, "a truncated record");
}

#[test]
fn nested_records_too_short_for_their_shape_are_refused_not_a_panic() {
    // A family body shorter than its `FamilyRec`.
    let mut short_family = Reply::new();
    short_family.put(tag::M_FAMILY, &[0; 3]).unwrap();
    assert!(
        render(SCOPE_METRICS, short_family.as_bytes()).is_err(),
        "a family body shorter than its record"
    );

    // A sample body shorter than its `SampleRec`.
    let mut tail = Reply::new();
    tail.put_text(tag::M_NAME, "g").unwrap();
    tail.put(tag::M_SAMPLE, &[0; 5]).unwrap();
    for scope in [SCOPE_METRICS, SCOPE_HOOKS] {
        assert!(
            render(scope, family_of(&tail).as_bytes()).is_err(),
            "a sample body shorter than its record, scope {scope}"
        );
    }

    // A label whose body is not a key and value pair.
    let sample = SampleRec {
        value: 1.0,
        bound: f64::NAN,
        ts_ms: 0,
        role: SAMPLE_VALUE,
        _r: 0,
    };
    let mut labels = Reply::new();
    labels.put(tag::M_LABEL, &[0xff; 3]).unwrap();
    let mut tail = Reply::new();
    tail.put_text(tag::M_NAME, "g").unwrap();
    tail.put_pod_tail(tag::M_SAMPLE, &sample, labels.as_bytes())
        .unwrap();
    for scope in [SCOPE_METRICS, SCOPE_HOOKS] {
        assert!(
            render(scope, family_of(&tail).as_bytes()).is_err(),
            "a label that is not a pair, scope {scope}"
        );
    }
}

#[test]
fn a_family_is_refused_invalid_for_what_it_may_not_hold_and_for_having_no_name() {
    let mut tail = Reply::new();
    tail.put_text(tag::M_HELP, "no name").unwrap();
    assert_eq!(
        refused(family_of(&tail).as_bytes()),
        (R_INVALID, "a metric family has no name".to_string())
    );

    let mut tail = Reply::new();
    tail.put_text(tag::M_NAME, "g").unwrap();
    tail.put_pair(tag::M_LABEL, "k", b"v").unwrap();
    assert_eq!(
        refused(family_of(&tail).as_bytes()),
        (
            R_INVALID,
            "a metric family holds a record that is not a name, help or sample".to_string()
        )
    );
}

#[test]
fn a_family_with_two_names_is_refused_invalid() {
    let mut tail = Reply::new();
    tail.put_text(tag::M_NAME, "first").unwrap();
    tail.put_text(tag::M_NAME, "second").unwrap();
    assert_eq!(
        refused(family_of(&tail).as_bytes()),
        (
            R_INVALID,
            "a metric family has more than one name".to_string()
        )
    );
}

#[test]
fn a_family_with_two_help_records_is_refused_invalid_even_when_the_first_is_empty() {
    let mut tail = Reply::new();
    tail.put_text(tag::M_NAME, "g").unwrap();
    tail.put_text(tag::M_HELP, "").unwrap();
    tail.put_text(tag::M_HELP, "second").unwrap();
    assert_eq!(
        refused(family_of(&tail).as_bytes()),
        (
            R_INVALID,
            "a metric family has more than one help record".to_string()
        )
    );
}

#[test]
fn a_family_accepts_a_late_name_with_optional_help() {
    let sample = SampleRec {
        value: 1.0,
        bound: f64::NAN,
        ts_ms: 0,
        role: SAMPLE_VALUE,
        _r: 0,
    };
    for (help, expected) in [
        (None, "# TYPE g gauge\ng 1\n"),
        (Some(""), "# TYPE g gauge\ng 1\n"),
        (Some("help"), "# HELP g help\n# TYPE g gauge\ng 1\n"),
    ] {
        let mut tail = Reply::new();
        tail.put_pod_tail(tag::M_SAMPLE, &sample, &[]).unwrap();
        if let Some(help) = help {
            tail.put_text(tag::M_HELP, help).unwrap();
        }
        tail.put_text(tag::M_NAME, "g").unwrap();
        let body = render(SCOPE_HOOKS, family_of(&tail).as_bytes()).unwrap();
        assert_eq!(body.as_slice(), expected.as_bytes());
    }
}

#[test]
fn a_sample_is_refused_invalid_for_what_it_may_not_hold_and_for_an_unknown_role() {
    let sample = SampleRec {
        value: 1.0,
        bound: f64::NAN,
        ts_ms: 0,
        role: SAMPLE_VALUE,
        _r: 0,
    };
    let mut labels = Reply::new();
    labels.put_text(tag::M_NAME, "not a label").unwrap();
    let mut tail = Reply::new();
    tail.put_text(tag::M_NAME, "g").unwrap();
    tail.put_pod_tail(tag::M_SAMPLE, &sample, labels.as_bytes())
        .unwrap();
    assert_eq!(
        refused(family_of(&tail).as_bytes()),
        (
            R_INVALID,
            "a metric sample holds a record that is not a label".to_string()
        )
    );

    let unknown = Sample {
        role: 99,
        ..value(1.0, &[])
    };
    assert_eq!(
        refused(records(&[family(FAMILY_GAUGE, "g", None, vec![unknown])]).as_bytes()),
        (
            R_INVALID,
            "a metric sample has a role this sink does not know".to_string()
        )
    );
}

mod custody {
    //! A private text never reaches the allocator unwiped: every block freed while `render` runs, the
    //! escaped, the normalized and the lossy copies and the answer's own buffer included, is searched
    //! for a canary. The same allocator counts what a scrape allocates.

    use busbar_plugin_sdk::ffi::test_watch::Watch;

    use super::*;

    #[global_allocator]
    static WATCH: Watch = Watch::new();

    const CANARY: &[u8] = b"export_prometheus_private_canary";

    /// How many blocks freed while rendering `families` still held the canary, which the
    /// exposition must hold.
    fn leaked(scope: u32, families: &[Family<'_>]) -> usize {
        let snap = records(families);
        let freed = WATCH.armed_here(CANARY, || {
            let body = render(scope, snap.as_bytes()).expect("renders");
            assert!(
                body.as_slice().windows(CANARY.len()).any(|w| w == CANARY),
                "the canary is in the exposition"
            );
        });
        freed.blocks_containing_canary
    }

    /// A label value of `prefix` then the canary: never copied (plain), copied escaped (a quote),
    /// copied lossily (not UTF-8).
    fn label_leaked(scope: u32, prefix: &[u8]) -> usize {
        let owner = [prefix, CANARY].concat();
        let sample = Sample {
            labels: vec![("owner", owner.as_slice())],
            ..value(1.0, &[])
        };
        leaked(
            scope,
            &[family(
                FAMILY_COUNTER,
                "private_total",
                Some("private help"),
                vec![sample],
            )],
        )
    }

    #[test]
    fn a_borrowed_value_is_never_copied_unwiped() {
        for scope in [SCOPE_METRICS, SCOPE_HOOKS] {
            assert_eq!(label_leaked(scope, b"plain-"), 0, "scope {scope}");
        }
    }

    #[test]
    fn an_escaped_copy_is_wiped_before_it_is_freed() {
        for scope in [SCOPE_METRICS, SCOPE_HOOKS] {
            assert_eq!(label_leaked(scope, b"quote\"-"), 0, "scope {scope}");
        }
    }

    #[test]
    fn a_lossy_copy_is_wiped_before_it_is_freed() {
        for scope in [SCOPE_METRICS, SCOPE_HOOKS] {
            assert_eq!(label_leaked(scope, b"\xff-"), 0, "scope {scope}");
        }
    }

    /// A family name and help that are not UTF-8 are copied too (lossily; the name normalized on
    /// `/metrics`), and every sample is written under that name.
    #[test]
    fn a_copied_family_name_and_help_are_wiped_before_they_are_freed() {
        let text = [b"\xff".as_slice(), CANARY].concat();
        let samples = || vec![value(1.0, &[]), value(2.0, &[("k", "v")])];
        for scope in [SCOPE_METRICS, SCOPE_HOOKS] {
            let families = [
                Family {
                    kind: FAMILY_HISTOGRAM,
                    name: &text,
                    help: None,
                    samples: vec![Sample {
                        role: SAMPLE_COUNT,
                        ..value(1.0, &[])
                    }],
                },
                Family {
                    kind: FAMILY_GAUGE,
                    name: b"g",
                    help: Some(&text),
                    samples: samples(),
                },
            ];
            assert_eq!(leaked(scope, &families), 0, "scope {scope}");
        }
    }

    /// An exposition larger than one answer (16 MiB) fails, and no buffer is allocated for it: 300
    /// samples of a family whose name is 64 KiB render to 19 MiB.
    #[test]
    fn an_exposition_larger_than_one_answer_fails_before_its_buffer_is_allocated() {
        let name = "n".repeat(64 << 10);
        let samples = (0..300).map(|_| value(1.0, &[])).collect();
        let snap = records(&[family(FAMILY_GAUGE, &name, None, samples)]);
        for scope in [SCOPE_METRICS, SCOPE_HOOKS] {
            let mut failed = None;
            let freed = WATCH.armed_here(b"", || {
                failed = render(scope, snap.as_bytes()).err();
            });
            let failed = failed.expect("larger than one answer");
            assert_eq!(failed.code(), F_LIMIT);
            assert_eq!(
                failed.text(),
                "the rendered snapshot exceeds the export answer limit"
            );
            assert!(
                freed.largest_alloc < 1 << 20,
                "scope {scope}: {} bytes allocated at once",
                freed.largest_alloc
            );
        }
    }

    /// A recorder's worth of families (counters, gauges, histograms of twelve buckets), `series`
    /// series each, handed in a scattered order as a hash-ordered recorder hands them.
    fn recorder(series: usize) -> Reply {
        const BOUNDS: [f64; 12] = [
            0.005,
            0.01,
            0.025,
            0.05,
            0.1,
            0.25,
            0.5,
            1.0,
            2.5,
            5.0,
            10.0,
            f64::INFINITY,
        ];
        fn sample(role: u32, value: f64, bound: f64, pool: &str) -> Sample<'_> {
            Sample {
                role,
                value,
                bound,
                labels: vec![
                    ("pool", pool.as_bytes()),
                    ("label", b"alpha-one"),
                    ("outcome", b"ok"),
                ],
            }
        }
        let pools: Vec<String> = (0..series)
            .map(|i| format!("pool-{:03}", i * 7919 % series))
            .collect();
        let names: Vec<String> = (0..12).map(|i| format!("busbar_family_{i:02}")).collect();
        let kinds = [FAMILY_COUNTER, FAMILY_GAUGE, FAMILY_HISTOGRAM];
        let families: Vec<Family<'_>> = names
            .iter()
            .zip(kinds.iter().cycle())
            .map(|(name, &kind)| {
                let samples = pools
                    .iter()
                    .flat_map(|pool| {
                        if kind == FAMILY_HISTOGRAM {
                            BOUNDS
                                .iter()
                                .map(|&bound| sample(SAMPLE_BUCKET, 3.0, bound, pool))
                                .chain([
                                    sample(SAMPLE_SUM, 12.5, f64::NAN, pool),
                                    sample(SAMPLE_COUNT, 36.0, f64::NAN, pool),
                                ])
                                .collect()
                        } else {
                            vec![sample(SAMPLE_VALUE, 1234.0, f64::NAN, pool)]
                        }
                    })
                    .collect();
                Family {
                    kind,
                    name: name.as_bytes(),
                    help: Some(b"a family of the recorder"),
                    samples,
                }
            })
            .collect();
        records(&families)
    }

    /// The blocks a scrape allocates do not grow with the samples it renders: the view's arenas, the
    /// buffer of the texts it writes itself (grown by doubling) and the answer.
    #[test]
    fn a_scrape_allocates_a_handful_of_blocks_however_many_samples_it_renders() {
        let cost = |scope: u32, series: usize| {
            let snap = recorder(series);
            let freed = WATCH.armed_here(b"", || {
                render(scope, snap.as_bytes()).expect("renders");
            });
            let started = std::time::Instant::now();
            for _ in 0..20 {
                render(scope, snap.as_bytes()).expect("renders");
            }
            eprintln!(
                "scope {scope}, {series} series a family: {} blocks, {} bytes (largest {}), {} us a scrape",
                freed.allocs,
                freed.alloc_bytes,
                freed.largest_alloc,
                started.elapsed().as_micros() / 20
            );
            freed.allocs
        };
        for (scope, small, large) in
            [SCOPE_METRICS, SCOPE_HOOKS].map(|scope| (scope, cost(scope, 4), cost(scope, 64)))
        {
            assert!(
                large <= small + 8 && large <= 24,
                "scope {scope}: {small} blocks for 4 series a family, {large} for 64"
            );
        }
    }
}

#[test]
fn each_scope_answers_its_content_type_within_the_documented_limit() {
    assert_eq!(
        crate::content_type(SCOPE_METRICS),
        "text/plain; version=0.0.4"
    );
    assert_eq!(
        crate::content_type(SCOPE_HOOKS),
        "text/plain; version=0.0.4; charset=utf-8"
    );
    assert_eq!(crate::MAX_OUT, 16 * 1024 * 1024, "the README's 16 MiB");
}
