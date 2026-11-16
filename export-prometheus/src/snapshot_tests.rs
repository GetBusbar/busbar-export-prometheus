// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! `render` over the records core builds (IF §8.5): one M_FAMILY per family (FamilyRec, then nested M_NAME,
//! M_HELP and M_SAMPLE*), each M_SAMPLE a SampleRec then nested M_LABEL pairs. The sample's name is never on the
//! wire: the plugin spells it from the family's name and the sample's role.

use busbar_plugin_abi::export::{
    tag, FamilyRec, SampleRec, FAMILY_COUNTER, FAMILY_GAUGE, FAMILY_HISTOGRAM, FAMILY_SUMMARY,
    SAMPLE_BUCKET, SAMPLE_COUNT, SAMPLE_QUANTILE, SAMPLE_SUM, SAMPLE_VALUE, SCOPE_HOOKS,
    SCOPE_METRICS,
};
use busbar_plugin_abi::fail::refused::{R_INVALID, R_UNSUPPORTED};
use busbar_plugin_abi::records::{Reply, Writer};

use crate::snapshot::render;

/// One sample as core would hand it.
struct S<'a> {
    role: u32,
    value: f64,
    bound: f64,
    labels: &'a [(&'a str, &'a [u8])],
}

fn value<'a>(value: f64, labels: &'a [(&'a str, &'a [u8])]) -> S<'a> {
    S {
        role: SAMPLE_VALUE,
        value,
        bound: f64::NAN,
        labels,
    }
}

fn part<'a>(role: u32, value: f64, bound: f64, labels: &'a [(&'a str, &'a [u8])]) -> S<'a> {
    S {
        role,
        value,
        bound,
        labels,
    }
}

fn family(w: &mut Reply, kind: u32, name: &str, help: Option<&str>, samples: &[S<'_>]) {
    let mut tail = Reply::new();
    tail.put_text(tag::M_NAME, name).unwrap();
    if let Some(help) = help {
        tail.put_text(tag::M_HELP, help).unwrap();
    }
    for s in samples {
        let mut labels = Reply::new();
        for (k, v) in s.labels {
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
    w.put_pod_tail(tag::M_FAMILY, &FamilyRec { kind, _r: 0 }, tail.as_bytes())
        .unwrap();
}

fn text(scope: u32, snapshot: &Reply) -> String {
    let body = render(scope, snapshot.as_bytes()).expect("the snapshot renders");
    String::from_utf8(body.as_bytes().to_vec()).unwrap()
}

#[test]
fn the_metrics_scope_orders_by_kind_then_name_and_closes_each_family_with_a_blank_line() {
    let mut snap = Reply::new();
    family(&mut snap, FAMILY_GAUGE, "up", None, &[value(1.0, &[])]);
    family(
        &mut snap,
        FAMILY_COUNTER,
        "requests_total",
        Some("requests served"),
        &[
            value(7.0, &[("route", b"b")]),
            value(3.0, &[("route", b"a")]),
        ],
    );
    assert_eq!(
        text(SCOPE_METRICS, &snap),
        "# HELP requests_total requests served\n\
         # TYPE requests_total counter\n\
         requests_total{route=\"a\"} 3\n\
         requests_total{route=\"b\"} 7\n\
         \n\
         # TYPE up gauge\n\
         up 1\n\
         \n"
    );
}

#[test]
fn a_histogram_spells_its_bucket_sum_and_count_names_and_the_le_label() {
    let l: &[(&str, &[u8])] = &[("route", b"a")];
    let mut snap = Reply::new();
    family(
        &mut snap,
        FAMILY_HISTOGRAM,
        "latency_seconds",
        Some("request latency"),
        &[
            part(SAMPLE_BUCKET, 1.0, 0.5, l),
            part(SAMPLE_BUCKET, 3.0, f64::INFINITY, l),
            part(SAMPLE_SUM, 1.5, f64::NAN, l),
            part(SAMPLE_COUNT, 3.0, f64::NAN, l),
        ],
    );
    assert_eq!(
        text(SCOPE_METRICS, &snap),
        "# HELP latency_seconds request latency\n\
         # TYPE latency_seconds histogram\n\
         latency_seconds_bucket{route=\"a\",le=\"0.5\"} 1\n\
         latency_seconds_bucket{route=\"a\",le=\"+Inf\"} 3\n\
         latency_seconds_sum{route=\"a\"} 1.5\n\
         latency_seconds_count{route=\"a\"} 3\n\
         \n"
    );
}

#[test]
fn a_summary_spells_its_quantile_label_and_keeps_the_family_name_for_quantiles() {
    let mut snap = Reply::new();
    family(
        &mut snap,
        FAMILY_SUMMARY,
        "rt",
        None,
        &[
            part(SAMPLE_QUANTILE, 0.25, 0.5, &[]),
            part(SAMPLE_QUANTILE, 0.75, 0.99, &[]),
            part(SAMPLE_SUM, 10.0, f64::NAN, &[]),
            part(SAMPLE_COUNT, 4.0, f64::NAN, &[]),
        ],
    );
    assert_eq!(
        text(SCOPE_METRICS, &snap),
        "# TYPE rt summary\n\
         rt{quantile=\"0.5\"} 0.25\n\
         rt{quantile=\"0.99\"} 0.75\n\
         rt_sum 10\n\
         rt_count 4\n\
         \n"
    );
}

#[test]
fn the_hooks_scope_keeps_identifiers_and_the_handed_sample_order_and_writes_no_blank_line() {
    let mut snap = Reply::new();
    family(
        &mut snap,
        FAMILY_COUNTER,
        "hook.calls",
        None,
        &[value(2.0, &[("hook", b"b")]), value(1.0, &[("hook", b"a")])],
    );
    family(
        &mut snap,
        FAMILY_GAUGE,
        "busbar_hook_up",
        None,
        &[value(1.0, &[])],
    );
    assert_eq!(
        text(SCOPE_HOOKS, &snap),
        "# TYPE busbar_hook_up gauge\n\
         busbar_hook_up 1\n\
         # TYPE hook.calls counter\n\
         hook.calls{hook=\"b\"} 2\n\
         hook.calls{hook=\"a\"} 1\n"
    );
}

#[test]
fn the_metrics_scope_normalizes_identifiers_and_escapes_values() {
    let mut snap = Reply::new();
    family(
        &mut snap,
        FAMILY_COUNTER,
        "a.b-c",
        Some("two\nlines \\ slash"),
        &[value(1.0, &[("k.x", b"q\"\\\nz")])],
    );
    assert_eq!(
        text(SCOPE_METRICS, &snap),
        "# HELP a_b_c two\\nlines \\\\ slash\n\
         # TYPE a_b_c counter\n\
         a_b_c{k_x=\"q\\\"\\\\\\nz\"} 1\n\
         \n"
    );
}

#[test]
fn numbers_are_spelled_as_a_prometheus_scrape_reads_them() {
    let mut snap = Reply::new();
    family(
        &mut snap,
        FAMILY_GAUGE,
        "g",
        None,
        &[
            value(f64::NAN, &[("n", b"nan")]),
            value(f64::INFINITY, &[("n", b"inf")]),
            value(f64::NEG_INFINITY, &[("n", b"ninf")]),
            value(0.1, &[("n", b"tenth")]),
            value(-2.0, &[("n", b"neg")]),
            value(1e21, &[("n", b"big")]),
        ],
    );
    assert_eq!(
        text(SCOPE_HOOKS, &snap),
        "# TYPE g gauge\n\
         g{n=\"nan\"} NaN\n\
         g{n=\"inf\"} +Inf\n\
         g{n=\"ninf\"} -Inf\n\
         g{n=\"tenth\"} 0.1\n\
         g{n=\"neg\"} -2\n\
         g{n=\"big\"} 1000000000000000000000\n"
    );
}

#[test]
fn a_label_value_that_is_not_utf8_reads_with_the_replacement_character() {
    let mut snap = Reply::new();
    family(
        &mut snap,
        FAMILY_GAUGE,
        "g",
        None,
        &[value(1.0, &[("k", b"a\xffb")])],
    );
    assert_eq!(
        text(SCOPE_HOOKS, &snap),
        "# TYPE g gauge\ng{k=\"a\u{fffd}b\"} 1\n"
    );
}

#[test]
fn an_empty_snapshot_renders_an_empty_body() {
    assert_eq!(text(SCOPE_METRICS, &Reply::new()), "");
}

#[test]
fn a_scope_this_sink_did_not_declare_is_refused() {
    let Err(err) = render(9, Reply::new().as_bytes()) else {
        panic!("scope 9 is not declared")
    };
    assert_eq!(err.code(), R_UNSUPPORTED);
}

#[test]
fn a_snapshot_that_is_not_one_family_record_per_family_is_refused_invalid() {
    let mut snap = Reply::new();
    snap.put_text(tag::M_NAME, "stray").unwrap();
    let Err(err) = render(SCOPE_METRICS, snap.as_bytes()) else {
        panic!("a stray record")
    };
    assert_eq!(err.code(), R_INVALID);

    let mut snap = Reply::new();
    family(&mut snap, FAMILY_GAUGE, "g", None, &[value(1.0, &[])]);
    let cut = &snap.as_bytes()[..snap.len() - 8];
    let Err(err) = render(SCOPE_METRICS, cut) else {
        panic!("a truncated record")
    };
    assert_eq!(err.code(), R_INVALID);
}

#[test]
fn a_family_without_a_name_is_refused_invalid() {
    let mut tail = Reply::new();
    tail.put_text(tag::M_HELP, "no name").unwrap();
    let mut snap = Reply::new();
    snap.put_pod_tail(
        tag::M_FAMILY,
        &FamilyRec {
            kind: FAMILY_GAUGE,
            _r: 0,
        },
        tail.as_bytes(),
    )
    .unwrap();
    let Err(err) = render(SCOPE_METRICS, snap.as_bytes()) else {
        panic!("no M_NAME")
    };
    assert_eq!(err.code(), R_INVALID);
}

mod custody {
    //! A private label value never reaches the allocator unwiped: every block freed while `render` runs, the
    //! escaped and the lossy copies and the answer's own buffer included, is searched for a canary.

    use busbar_plugin_test::Watch;

    use super::*;

    #[global_allocator]
    static WATCH: Watch = Watch::new();

    const CANARY: &[u8] = b"export_prometheus_private_canary";

    /// How many blocks freed while rendering still held the canary.
    fn leaked(scope: u32, prefix: &[u8]) -> usize {
        let owner = value_with(prefix);
        let mut snap = Reply::new();
        family(
            &mut snap,
            FAMILY_COUNTER,
            "private_total",
            Some("private help"),
            &[value(1.0, &[("owner", owner.as_slice())])],
        );
        let freed = WATCH.armed_here(CANARY, || {
            let body = render(scope, snap.as_bytes()).expect("renders");
            assert!(
                body.as_bytes().windows(CANARY.len()).any(|w| w == CANARY),
                "the canary is in the exposition"
            );
        });
        freed.blocks_containing_canary
    }

    fn value_with(prefix: &[u8]) -> Vec<u8> {
        [prefix, CANARY].concat()
    }

    #[test]
    fn a_borrowed_value_is_never_copied_unwiped() {
        for scope in [SCOPE_METRICS, SCOPE_HOOKS] {
            assert_eq!(leaked(scope, b"plain-"), 0, "scope {scope}");
        }
    }

    #[test]
    fn an_escaped_copy_is_wiped_before_it_is_freed() {
        for scope in [SCOPE_METRICS, SCOPE_HOOKS] {
            assert_eq!(leaked(scope, b"quote\"-"), 0, "scope {scope}");
        }
    }

    #[test]
    fn a_lossy_copy_is_wiped_before_it_is_freed() {
        for scope in [SCOPE_METRICS, SCOPE_HOOKS] {
            assert_eq!(leaked(scope, b"\xff-"), 0, "scope {scope}");
        }
    }
}
