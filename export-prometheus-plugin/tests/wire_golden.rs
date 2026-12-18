// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! `wire_golden.txt` pins the plugin's answers byte for byte, including both render scopes and
//! refusals for malformed snapshots and settings. A changed byte fails here with the transcript.

mod golden;

use busbar_plugin_sdk::export::{
    tag, FamilyRec, SampleRec, FAMILY_COUNTER, FAMILY_GAUGE, FAMILY_HISTOGRAM, FAMILY_SUMMARY,
    SAMPLE_BUCKET, SAMPLE_COUNT, SAMPLE_QUANTILE, SAMPLE_SUM, SAMPLE_VALUE, SCOPE_HOOKS,
    SCOPE_METRICS,
};
use busbar_plugin_sdk::records::{tag as rec_tag, FailRec, Records, Reply, Writer};
use busbar_plugin_sdk::typed::failed::F_LIMIT;
use busbar_plugin_sdk::types::Status;

/// One sample record: its role, value and bound, then its labels (a `(tag, key, value)` each).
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

/// One family record of `kind` over `parts` (each a ready nested record).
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

/// A well-formed counter, gauge, histogram, summary and an unknown kind, with labels that escape and names that
/// normalize.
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

/// Names, helps and labels that are not UTF-8.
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

/// A counter and a gauge claim the same normalized name, so both scopes must refuse the snapshot.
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

/// Snapshots core must refuse, each in its own way.
fn malformed() -> Vec<Vec<u8>> {
    let ok_sample = sample(SAMPLE_VALUE, 1.0, f64::NAN, &[]);
    let mut short_sample = Reply::new();
    short_sample.put(tag::M_SAMPLE, &[0; 4]).unwrap();
    let mut short_family = Reply::new();
    short_family.put(tag::M_FAMILY, &[0; 4]).unwrap();
    let whole = typical();
    vec![
        // a record at the top that is not a family
        join(&[name(b"stray")]),
        join(&[
            family(FAMILY_GAUGE, &[&name(b"g"), &ok_sample]),
            name(b"stray"),
        ]),
        // truncated, and a framing fault inside a family
        whole[..whole.len() - 8].to_vec(),
        whole[..20].to_vec(),
        vec![1, 2, 3],
        // a family with no name, two names, two helps, an unknown record
        join(&[family(FAMILY_GAUGE, &[&ok_sample])]),
        join(&[family(FAMILY_GAUGE, &[&name(b"a"), &name(b"b")])]),
        join(&[family(
            FAMILY_GAUGE,
            &[&name(b"a"), &help(b"x"), &help(b"y")],
        )]),
        join(&[family(FAMILY_GAUGE, &[&name(b"a"), &text(tag::BODY, b"z")])]),
        // a sample of a role this sink does not know, one with a non-label record, one too short, a family too short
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
        // an unknown sample role (99) inside an otherwise good second family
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
    // The settings: the main one renders everything; the rest only prove open, check and one render.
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
    // Deliver and confirm are not this sink's: refused the same way.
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

/// The largest body each scope's answer holds renders; one byte more fails `F_LIMIT` before anything is
/// written. The answer's framing (the content type record, two record heads) counts against its 16 MiB.
#[test]
fn a_body_at_the_framed_answer_limit_renders_and_one_byte_more_fails_f_limit() {
    let plugin = &busbar_export_prometheus_plugin::PLUGIN;
    // `# TYPE g gauge\n` and `g{k="` `"} 1\n` around the value; `/metrics` closes with a blank line.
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
            let wire = golden::export(
                plugin,
                br#"{"buffer_seconds":60}"#,
                &[],
                &[(scope, &snapshot)],
                &[],
                |_| Vec::new(),
            );
            let render = wire
                .lines()
                .find(|line| line.starts_with("render.0 "))
                .expect("a render crossing");
            let mut parts = render.split_whitespace();
            let _label = parts.next().unwrap();
            let status: u32 = parts.next().unwrap().parse().unwrap();
            let hex = parts.next().unwrap();
            let mut answer = Vec::with_capacity(hex.len() / 2);
            let (pairs, rem) = hex.as_bytes().as_chunks::<2>();
            assert!(rem.is_empty(), "scope {scope}: odd hex length");
            for pair in pairs {
                let s = std::str::from_utf8(pair).unwrap();
                answer.push(u8::from_str_radix(s, 16).unwrap());
            }
            if over == 0 {
                assert_eq!(status, Status::OK.0, "scope {scope}");
                let has_body = Records::new(&answer)
                    .map(|r| r.expect("valid record"))
                    .any(|r| r.tag == tag::BODY);
                assert!(has_body, "scope {scope} expected BODY record");
            } else {
                assert_eq!(status, Status::FAILED.0, "scope {scope}, one byte over");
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
