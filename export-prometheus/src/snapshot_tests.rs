// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! `render` over the records core builds (IF §8.5): what it refuses, and what it does with memory
//! (an answer that cannot be given). The exposition's bytes are pinned in `crate::scrape_tests`.

use busbar_plugin_sdk::export::{
    tag, FamilyRec, SampleRec, FAMILY_GAUGE, SAMPLE_VALUE, SCOPE_HOOKS, SCOPE_METRICS,
};
use busbar_plugin_sdk::fail::failed::F_LIMIT;
use busbar_plugin_sdk::fail::refused::R_INVALID;
use busbar_plugin_sdk::records::{Reply, Writer};

use crate::snapshot::render;
use crate::testmodel::{family, records, value, Sample};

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

/// An exposition larger than one answer (16 MiB) fails with F_LIMIT: 300 samples of a family whose name is
/// 64 KiB render to 19 MiB. (The "no buffer is allocated for it" half needs the allocation watch: see the MR list.)
#[test]
fn an_exposition_larger_than_one_answer_fails() {
    let name = "n".repeat(64 << 10);
    let samples = (0..300).map(|_| value(1.0, &[])).collect();
    let snap = records(&[family(FAMILY_GAUGE, &name, None, samples)]);
    for scope in [SCOPE_METRICS, SCOPE_HOOKS] {
        let failed = render(scope, snap.as_bytes())
            .err()
            .expect("larger than one answer");
        assert_eq!(failed.code(), F_LIMIT);
        assert_eq!(
            failed.text(),
            "the rendered snapshot exceeds the export answer limit"
        );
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
