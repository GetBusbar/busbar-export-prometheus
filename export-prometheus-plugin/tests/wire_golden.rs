// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Pins every wire crossing against `wire_golden.txt` byte for byte.

mod golden;

use busbar_plugin_sdk::export::{
    tag, FamilyRec, SampleRec, FAMILY_COUNTER, FAMILY_GAUGE, FAMILY_HISTOGRAM, FAMILY_SUMMARY,
    SAMPLE_BUCKET, SAMPLE_COUNT, SAMPLE_QUANTILE, SAMPLE_SUM, SAMPLE_VALUE, SCOPE_HOOKS,
    SCOPE_METRICS,
};
use busbar_plugin_sdk::records::{tag as rec_tag, FailRec, Records, Reply, Writer};
use busbar_plugin_sdk::typed::failed::F_LIMIT;
use busbar_plugin_sdk::types::Status;

fn sample(role: u32, value: f64, bound: f64, labels: &[(u16, &str, &[u8])]) -> Reply {
    let mut tail = Reply::new();
    for &(t, key, val) in labels {
        tail.put_pair(t, key, val).unwrap();
    }
    let rec = SampleRec {
        value,
        bound,
        ts_ms: 7,
        role,
        _r: 0,
    };
    let mut out = Reply::new();
    out.put_pod_tail(tag::M_SAMPLE, &rec, tail.as_bytes())
        .unwrap();
    out
}

fn family(kind: u32, parts: &[&Reply]) -> Reply {
    let mut tail = Reply::new();
    for part in parts {
        tail.put_records(part).unwrap();
    }
    let mut out = Reply::new();
    out.put_pod_tail(tag::M_FAMILY, &FamilyRec { kind, _r: 0 }, tail.as_bytes())
        .unwrap();
    out
}

fn text(t: u16, body: &[u8]) -> Reply {
    let mut out = Reply::new();
    out.put(t, body).unwrap();
    out
}

fn name(n: &[u8]) -> Reply {
    text(tag::M_NAME, n)
}

fn help(h: &[u8]) -> Reply {
    text(tag::M_HELP, h)
}

fn join(records: &[Reply]) -> Vec<u8> {
    let mut out = Reply::new();
    for r in records {
        out.put_records(r).unwrap();
    }
    out.as_bytes().to_vec()
}

fn typical() -> Vec<u8> {
    let l = |k: &str, v: &[u8]| (tag::M_LABEL, k.to_string(), v.to_vec());
    let labelled = |role, value, bound, labels: Vec<(u16, String, Vec<u8>)>| {
        let labels: Vec<(u16, &str, &[u8])> = labels
            .iter()
            .map(|(t, k, v)| (*t, k.as_str(), v.as_slice()))
            .collect();
        sample(role, value, bound, &labels)
    };
    let keyed = |value, key: &[u8]| labelled(SAMPLE_VALUE, value, f64::NAN, vec![l("k", key)]);
    join(&[
        family(
            FAMILY_COUNTER,
            &[
                &name(b"requests.total"),
                &help(b"how many\nrequests \\ ok"),
                &labelled(
                    SAMPLE_VALUE,
                    12.0,
                    f64::NAN,
                    vec![l("route", b"/a\"b"), l("code", b"200")],
                ),
                &labelled(
                    SAMPLE_VALUE,
                    3.0,
                    f64::NAN,
                    vec![l("route", b"/c"), l("co-de", b"500")],
                ),
            ],
        ),
        family(
            FAMILY_GAUGE,
            &[
                &name(b"temp"),
                &labelled(SAMPLE_VALUE, -1.5, f64::NAN, vec![]),
                &labelled(SAMPLE_VALUE, 0.0, f64::NAN, vec![l("a", b"1")]),
            ],
        ),
        family(
            FAMILY_HISTOGRAM,
            &[
                &name(b"latency_seconds"),
                &help(b"latency"),
                &labelled(SAMPLE_BUCKET, 1.0, 0.5, vec![l("m", b"get")]),
                &labelled(SAMPLE_BUCKET, 4.0, 1.0, vec![l("m", b"get")]),
                &labelled(SAMPLE_BUCKET, 5.0, f64::INFINITY, vec![l("m", b"get")]),
                &labelled(SAMPLE_SUM, 2.25, f64::NAN, vec![l("m", b"get")]),
                &labelled(SAMPLE_COUNT, 5.0, f64::NAN, vec![l("m", b"get")]),
            ],
        ),
        family(
            FAMILY_SUMMARY,
            &[
                &name(b"size"),
                &labelled(SAMPLE_QUANTILE, 10.0, 0.5, vec![]),
                &labelled(SAMPLE_QUANTILE, 99.0, 0.99, vec![]),
                &labelled(SAMPLE_SUM, 1000.0, f64::NAN, vec![]),
                &labelled(SAMPLE_COUNT, 20.0, f64::NAN, vec![]),
            ],
        ),
        family(
            99,
            &[
                &name(b"odd name:with.colon"),
                &keyed(1e300, b"v"),
                &labelled(SAMPLE_VALUE, f64::NAN, f64::NAN, vec![]),
                &keyed(f64::INFINITY, b"1"),
                &keyed(f64::NEG_INFINITY, b"2"),
                &keyed(-0.0, b"3"),
                &keyed(9_007_199_254_740_993.0, b"4"),
                &keyed(0.1, b"5"),
            ],
        ),
    ])
}

fn not_utf8() -> Vec<u8> {
    join(&[family(
        FAMILY_COUNTER,
        &[
            &name(b"bad\xffname"),
            &help(b"h\xc3("),
            &sample(
                SAMPLE_VALUE,
                1.0,
                f64::NAN,
                &[
                    (tag::M_LABEL, "k", &b"v\xe2\x82"[..]),
                    (tag::M_LABEL, "\u{e9}key", &b"x"[..]),
                ],
            ),
        ],
    )])
}

fn collide() -> Vec<u8> {
    let s = |v, key: &'static str, val: &'static [u8]| {
        sample(SAMPLE_VALUE, v, f64::NAN, &[(tag::M_LABEL, key, val)])
    };
    join(&[
        family(
            FAMILY_COUNTER,
            &[
                &name(b"a.b"),
                &help(b""),
                &s(1.0, "z", b"1"),
                &s(2.0, "a", b"2"),
            ],
        ),
        family(
            FAMILY_COUNTER,
            &[&name(b"a_b"), &help(b"second"), &s(3.0, "z", b"1")],
        ),
        family(FAMILY_GAUGE, &[&name(b"a_b"), &s(4.0, "q", b"1")]),
        family(FAMILY_COUNTER, &[&name(b"empty")]),
    ])
}

fn malformed() -> Vec<Vec<u8>> {
    let ok_sample = sample(SAMPLE_VALUE, 1.0, f64::NAN, &[]);
    let mut short_sample = Reply::new();
    short_sample.put(tag::M_SAMPLE, &[0; 4]).unwrap();
    let mut short_family = Reply::new();
    short_family.put(tag::M_FAMILY, &[0; 4]).unwrap();
    let whole = typical();
    vec![
        join(&[name(b"stray")]),
        join(&[
            family(FAMILY_GAUGE, &[&name(b"g"), &ok_sample]),
            name(b"stray"),
        ]),
        whole[..whole.len() - 8].to_vec(),
        whole[..20].to_vec(),
        vec![1, 2, 3],
        join(&[family(FAMILY_GAUGE, &[&ok_sample])]),
        join(&[family(FAMILY_GAUGE, &[&name(b"a"), &name(b"b")])]),
        join(&[family(
            FAMILY_GAUGE,
            &[&name(b"a"), &help(b"x"), &help(b"y")],
        )]),
        join(&[family(FAMILY_GAUGE, &[&name(b"a"), &text(tag::BODY, b"z")])]),
        join(&[family(
            FAMILY_GAUGE,
            &[&name(b"a"), &sample(99, 1.0, 0.0, &[])],
        )]),
        join(&[family(
            FAMILY_GAUGE,
            &[
                &name(b"a"),
                &sample(SAMPLE_VALUE, 1.0, 0.0, &[(tag::BODY, "k", &b"v"[..])]),
            ],
        )]),
        join(&[family(FAMILY_GAUGE, &[&name(b"a"), &short_sample])]),
        join(&[short_family]),
        join(&[
            family(FAMILY_GAUGE, &[&name(b"ok"), &ok_sample]),
            family(FAMILY_GAUGE, &[&name(b"a"), &sample(99, 1.0, 0.0, &[])]),
        ]),
    ]
}

#[test]
fn the_wire_is_the_recorded_golden() {
    let plugin = &busbar_export_prometheus_plugin::PLUGIN;
    let mut snapshots: Vec<Vec<u8>> = vec![Vec::new(), typical(), not_utf8(), collide()];
    snapshots.extend(malformed());
    let mut renders = Vec::new();
    for scope in [SCOPE_METRICS, SCOPE_HOOKS, 2, 9] {
        for snapshot in &snapshots {
            renders.push((scope, snapshot.as_slice()));
        }
    }
    let one = [(SCOPE_METRICS, snapshots[1].as_slice())];
    let mut wire = String::new();
    wire += &golden::export(
        plugin,
        br#"{"buffer_seconds":60}"#,
        &[],
        &renders,
        &[],
        |_| Vec::new(),
    );
    for settings in [
        &br#"{"buffer_seconds":1,"key_gauge_limit":0}"#[..],
        br#"{"buffer_seconds":18446744073709551615,"key_gauge_limit":5}"#,
        br#"{"buffer_seconds":0}"#,
        br#"{"key_gauge_limit":5}"#,
        br#"{"buffer_seconds":-1}"#,
        br#"{"buffer_seconds":1.5}"#,
        br#"{"buffer_seconds":"60"}"#,
        br#"{"buffer_seconds":60,"extra":true}"#,
        br#"{"buffer_seconds":60,}"#,
        br#"{"buffer_seconds":60}x"#,
        br#"{}"#,
        b"",
        b"[1]",
        b"null",
    ] {
        wire += &golden::export(plugin, settings, &[], &one, &[], |_| Vec::new());
    }
    wire += &golden::export(
        plugin,
        br#"{"buffer_seconds":60}"#,
        &[golden::Deliver {
            stream: 0,
            delivery: 1,
            attempt: 1,
            lines: &[&b"x"[..]],
        }],
        &[],
        &[3],
        |_| Vec::new(),
    );
    assert!(
        wire == std::hint::black_box(include_str!("wire_golden.txt")),
        "the wire moved; this image answers:\n<<<GOLDEN\n{wire}GOLDEN>>>"
    );
}

#[test]
fn a_body_at_the_framed_answer_limit_renders_and_one_byte_more_fails_f_limit() {
    let plugin = &busbar_export_prometheus_plugin::PLUGIN;
    // Framing overhead around the value: `# TYPE g gauge\n` + `g{k="` + `"} 1\n` (+ trailing `\n` for metrics).
    for (scope, body_limit, around) in [
        (SCOPE_METRICS, 16_777_168usize, 26),
        (SCOPE_HOOKS, 16_777_160, 25),
    ] {
        for over in [0, 1] {
            // Each escaped quote adds one output byte, leaving room for the input record headers.
            const QUOTES: usize = 128;
            let mut value = vec![b'v'; body_limit - around + over - QUOTES];
            value[..QUOTES].fill(b'"');
            let snapshot = join(&[family(
                FAMILY_GAUGE,
                &[
                    &name(b"g"),
                    &sample(
                        SAMPLE_VALUE,
                        1.0,
                        f64::NAN,
                        &[(tag::M_LABEL, "k", value.as_slice())],
                    ),
                ],
            )]);
            // Use a host ceiling strictly larger than 16 MiB so only the plugin's own `body_limit`
            // can reject the one-byte-over case.
            let (status, answer) = golden::render_within(
                plugin,
                br#"{"buffer_seconds":60}"#,
                (16 << 20) + 4096,
                scope,
                &snapshot,
            );
            if over == 0 {
                assert_eq!(status, Status::OK, "scope {scope}");
                let has_body = Records::new(&answer)
                    .map(|r| r.expect("valid record"))
                    .any(|r| r.tag == tag::BODY);
                assert!(has_body, "scope {scope} expected BODY record");
            } else {
                assert_eq!(status, Status::FAILED, "scope {scope}, one byte over");
                let recs: Vec<_> = Records::new(&answer)
                    .map(|r| r.expect("valid fail record"))
                    .collect();
                assert_eq!(
                    recs.len(),
                    1,
                    "scope {scope}, expected only FAIL record (no BODY or CONTENT_TYPE)"
                );
                assert_eq!(recs[0].tag, rec_tag::FAIL);
                let (fail, tail) = recs[0].pod_tail::<FailRec>().expect("FailRec");
                assert_eq!(fail.status, Status::FAILED.0);
                assert_eq!(fail.code, F_LIMIT);
                assert_eq!(
                    std::str::from_utf8(tail).unwrap(),
                    "the rendered snapshot exceeds the export answer limit"
                );
            }
        }
    }
}

#[test]
fn a_rendering_over_a_lower_host_ceiling_fails_f_limit_in_the_same_words() {
    let plugin = &busbar_export_prometheus_plugin::PLUGIN;
    let snapshot = typical();
    for scope in [SCOPE_METRICS, SCOPE_HOOKS] {
        let render = |ceiling| {
            golden::render_within(
                plugin,
                br#"{"buffer_seconds":60}"#,
                ceiling,
                scope,
                &snapshot,
            )
        };
        let (status, answer) = render(4096);
        assert_eq!(status, Status::OK, "scope {scope}");
        assert!(answer.len() > 256, "scope {scope}: {}", answer.len());

        let (status, answer) = render(256);
        assert_eq!(status, Status::FAILED, "scope {scope}");
        let recs: Vec<_> = Records::new(&answer)
            .map(|r| r.expect("valid fail record"))
            .collect();
        assert_eq!(recs.len(), 1, "scope {scope}, expected only a FAIL record");
        assert_eq!(recs[0].tag, rec_tag::FAIL);
        let (fail, tail) = recs[0].pod_tail::<FailRec>().expect("FailRec");
        assert_eq!(fail.code, F_LIMIT);
        assert_eq!(
            std::str::from_utf8(tail).unwrap(),
            "the rendered snapshot exceeds the export answer limit"
        );
    }
}

#[test]
fn undeclared_scopes_return_an_empty_body_across_the_wire() {
    let plugin = &busbar_export_prometheus_plugin::PLUGIN;
    let snapshot = typical();
    for scope in [0, 3, 9, u32::MAX] {
        assert_ne!(scope, SCOPE_METRICS);
        assert_ne!(scope, SCOPE_HOOKS);
        let (status, answer) =
            golden::render_within(plugin, br#"{"buffer_seconds":60}"#, 4096, scope, &snapshot);
        assert_eq!(status, Status::OK, "undeclared scope {scope}");
        let body = Records::new(&answer)
            .map(|r| r.expect("valid record"))
            .find(|r| r.tag == tag::BODY)
            .expect("BODY record");
        assert!(
            body.body.is_empty(),
            "undeclared scope {scope} must be empty"
        );
    }
}

#[test]
fn merged_same_kind_families_render_as_one_block_across_the_wire() {
    let plugin = &busbar_export_prometheus_plugin::PLUGIN;
    let s = |v, key: &'static str, val: &'static [u8]| {
        sample(SAMPLE_VALUE, v, f64::NAN, &[(tag::M_LABEL, key, val)])
    };
    let snapshot = join(&[
        family(
            FAMILY_COUNTER,
            &[
                &name(b"a.b"),
                &help(b""),
                &s(1.0, "z", b"1"),
                &s(2.0, "a", b"2"),
            ],
        ),
        family(
            FAMILY_COUNTER,
            &[&name(b"a_b"), &help(b"second"), &s(3.0, "b", b"3")],
        ),
    ]);
    for (scope, expected) in [
        (
            SCOPE_METRICS,
            "# HELP a_b second\n# TYPE a_b counter\n\
             a_b{a=\"2\"} 2\na_b{b=\"3\"} 3\na_b{z=\"1\"} 1\n\n",
        ),
        (
            SCOPE_HOOKS,
            "# HELP a_b second\n# TYPE a_b counter\n\
             a_b{z=\"1\"} 1\na_b{a=\"2\"} 2\na_b{b=\"3\"} 3\n",
        ),
    ] {
        let (status, answer) =
            golden::render_within(plugin, br#"{"buffer_seconds":60}"#, 4096, scope, &snapshot);
        assert_eq!(status, Status::OK, "scope {scope}");
        let body = Records::new(&answer)
            .map(|r| r.expect("valid record"))
            .find(|r| r.tag == tag::BODY)
            .expect("BODY record");
        assert_eq!(
            std::str::from_utf8(body.body).unwrap(),
            expected,
            "scope {scope}"
        );
    }
}
