// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! `render` over the records core builds (IF §8.5): what it refuses. The exposition's bytes are pinned in
//! `crate::scrape_tests`.

use crate::testmodel::{family, records, value, Sample};
use busbar_plugin_sdk::export::{tag, FamilyRec, SampleRec, FAMILY_GAUGE, SAMPLE_VALUE};
use busbar_plugin_sdk::records::{Reply, Writer};
use busbar_plugin_sdk::secure::SecureVec;
use busbar_plugin_sdk::typed::export::{Scope, Snapshot};
use busbar_plugin_sdk::typed::{failed::F_LIMIT, refused::R_INVALID, Fail};

/// The sink's render over the records `bytes`, read through the SDK's snapshot view.
fn render(scope: Scope, bytes: &[u8]) -> Result<SecureVec, Fail> {
    crate::snapshot::render(scope, Snapshot::new(bytes))
}

/// The refusal of `snapshot`: its code and its words.
fn refused(snapshot: &[u8]) -> (u32, String) {
    let Err(err) = render(Scope::METRICS, snapshot) else {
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
    let err = render(Scope::METRICS, short_family.as_bytes())
        .expect_err("a family body shorter than its record");
    assert_eq!(err.code(), R_INVALID);

    // A sample body shorter than its `SampleRec`.
    let mut tail = Reply::new();
    tail.put_text(tag::M_NAME, "g").unwrap();
    tail.put(tag::M_SAMPLE, &[0; 5]).unwrap();
    for scope in [Scope::METRICS, Scope::HOOKS] {
        let err = render(scope, family_of(&tail).as_bytes())
            .expect_err("a sample body shorter than its record");
        assert_eq!(err.code(), R_INVALID, "scope {scope:?}");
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
    for scope in [Scope::METRICS, Scope::HOOKS] {
        let err =
            render(scope, family_of(&tail).as_bytes()).expect_err("a label that is not a pair");
        assert_eq!(err.code(), R_INVALID, "scope {scope:?}");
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
fn an_empty_family_name_or_label_key_is_refused_invalid() {
    let empty_name = records(&[family(FAMILY_GAUGE, "", None, vec![value(1.0, &[])])]);
    for scope in [Scope::METRICS, Scope::HOOKS] {
        let err = render(scope, empty_name.as_bytes()).expect_err("empty family name");
        assert_eq!(err.code(), R_INVALID, "scope {scope:?}");
        assert_eq!(err.text(), "a metric family name is empty");
    }

    let empty_label = records(&[family(
        FAMILY_GAUGE,
        "g",
        None,
        vec![value(1.0, &[("", "v")])],
    )]);
    for scope in [Scope::METRICS, Scope::HOOKS] {
        let err = render(scope, empty_label.as_bytes()).expect_err("empty label key");
        assert_eq!(err.code(), R_INVALID, "scope {scope:?}");
        assert_eq!(err.text(), "a metric label key is empty");
    }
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
        let body = render(Scope::HOOKS, family_of(&tail).as_bytes()).unwrap();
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

#[test]
fn each_scope_answers_its_content_type_within_the_documented_limit() {
    assert_eq!(
        crate::content_type(Scope::METRICS),
        "text/plain; version=0.0.4"
    );
    assert_eq!(
        crate::content_type(Scope::HOOKS),
        "text/plain; version=0.0.4; charset=utf-8"
    );
    assert_eq!(crate::MAX_OUT, 16 * 1024 * 1024, "the README's 16 MiB");
}

#[test]
fn render_enforces_max_out_with_f_limit() {
    let name = "m".repeat(2_000);
    let ids: Vec<String> = (0..9_000).map(|i| i.to_string()).collect();
    let samples: Vec<_> = ids
        .iter()
        .map(|id| value(1.0, &[("i", id.as_str())]))
        .collect();
    let snap = records(&[family(FAMILY_GAUGE, &name, None, samples)]);
    for scope in [Scope::METRICS, Scope::HOOKS] {
        let Err(err) = render(scope, snap.as_bytes()) else {
            panic!("rendering >16 MiB must fail for scope {scope:?}");
        };
        assert_eq!(err.code(), F_LIMIT, "scope {scope:?}");
    }
}

#[cfg(feature = "golden")]
#[test]
fn render_returns_empty_body_on_undeclared_scopes() {
    use busbar_plugin_sdk::export::{self as kind, tag as etag, SCOPE_METRICS};
    use busbar_plugin_sdk::ffi::host::{OpenAnswer, OutLease};
    use busbar_plugin_sdk::ffi::image::Admitted;
    use busbar_plugin_sdk::host::Host;
    use busbar_plugin_sdk::host_side::host_vt::{host, CryptoOut, HostCrypto, Req, StreamDigest};
    use busbar_plugin_sdk::records::Records;
    use busbar_plugin_sdk::types::{Bytes, Status};

    struct NoCrypto;
    impl HostCrypto for NoCrypto {
        fn crypto(_: &Req<'_>) -> CryptoOut {
            CryptoOut::written(0, |_| Err(1))
        }
        fn random(_: &mut [u8]) -> Result<(), u32> {
            Err(1)
        }
        fn hmac_sha256_parts(_: &[u8], _: &[&[u8]]) -> Result<[u8; 32], u32> {
            Err(1)
        }
        fn digest_stream(_: u32) -> Result<Box<dyn StreamDigest>, u32> {
            Err(1)
        }
    }
    static HOST: Host = host::<NoCrypto>();

    let image = Admitted::linked(&crate::PLUGIN).expect("linked image");
    let mut open_lease = OutLease::new(vec![0; 4096], crate::MAX_OUT).expect("out lease");
    let OpenAnswer::Done(status, Some(inst)) = image.open::<kind::Marker>(
        &HOST,
        br#"{"buffer_seconds":60}"#.to_vec(),
        0,
        &mut open_lease,
    ) else {
        panic!("open failed");
    };
    assert_eq!(status, Status::OK);

    let snap = records(&[family(FAMILY_GAUGE, "g", None, vec![value(1.0, &[])])]);
    let call_render = |scope: u32| {
        let mut lease = OutLease::new(vec![0; 4096], crate::MAX_OUT).expect("out lease");
        let status = kind::pack::render(0, scope, Bytes::new(snap.as_bytes()), |c| {
            inst.call(kind::slot::render, c, &mut lease)
        });
        assert_eq!(status, Status::OK, "scope {scope}");
        let answer = lease.with_answer(<[u8]>::to_vec);
        let mut recs = Records::new(&answer);
        let ct = recs
            .next()
            .expect("content type")
            .expect("valid content type");
        assert_eq!(ct.tag, etag::CONTENT_TYPE);
        let body = recs.next().expect("body").expect("valid body");
        assert_eq!(body.tag, etag::BODY);
        assert!(recs.next().is_none(), "unexpected trailing record");
        body.body.to_vec()
    };

    assert_eq!(call_render(SCOPE_METRICS), b"# TYPE g gauge\ng 1\n\n");
    for scope in [0, 3, 9, u32::MAX] {
        assert!(
            call_render(scope).is_empty(),
            "undeclared scope {scope} must answer empty body"
        );
    }
}
