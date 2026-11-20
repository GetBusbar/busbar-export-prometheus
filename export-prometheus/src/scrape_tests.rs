// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Scrape exposition pinning tests and reference-renderer equivalence checks.

use busbar_plugin_sdk::export::{
    FAMILY_COUNTER, FAMILY_GAUGE, FAMILY_HISTOGRAM, FAMILY_SUMMARY, SAMPLE_BUCKET, SAMPLE_COUNT,
    SAMPLE_QUANTILE, SAMPLE_SUM, SAMPLE_VALUE, SCOPE_HOOKS, SCOPE_METRICS,
};
use busbar_plugin_sdk::typed::refused::R_INVALID;

use crate::reference_render;
use crate::testmodel::{
    family, part, render, scrape, value, Family, MetricFamily, MetricSample, Sample,
};

const UNTYPED: u32 = 0;

fn every_kind<'a>() -> Vec<Family<'a>> {
    let a: &[(&str, &str)] = &[("pool", "a")];
    let b: &[(&str, &str)] = &[("pool", "b")];
    vec![
        family(
            FAMILY_HISTOGRAM,
            "lat.seconds",
            Some("Latency\nin seconds"),
            vec![
                part(SAMPLE_BUCKET, 1.0, 0.5, b),
                part(SAMPLE_BUCKET, 3.0, f64::INFINITY, b),
                part(SAMPLE_SUM, 1.5, f64::NAN, b),
                part(SAMPLE_COUNT, 3.0, f64::NAN, b),
                part(SAMPLE_BUCKET, 0.0, 0.5, a),
                part(SAMPLE_BUCKET, 2.0, f64::INFINITY, a),
                part(SAMPLE_SUM, 0.25, f64::NAN, a),
                part(SAMPLE_COUNT, 2.0, f64::NAN, a),
            ],
        ),
        family(
            FAMILY_COUNTER,
            "requests_total",
            None,
            vec![
                value(7.0, &[("code", "500")]),
                value(1e21, &[("code", "200")]),
            ],
        ),
        family(
            FAMILY_GAUGE,
            "temp",
            Some("Temp"),
            vec![
                value(f64::NAN, &[("room", "a\"b\\c\nd")]),
                value(f64::NEG_INFINITY, &[("room", "x")]),
                value(f64::INFINITY, &[("room", "m")]),
            ],
        ),
        family(
            FAMILY_SUMMARY,
            "rt",
            None,
            vec![
                part(SAMPLE_QUANTILE, 0.25, 0.5, &[]),
                part(SAMPLE_QUANTILE, 0.75, 0.99, &[]),
                part(SAMPLE_SUM, 10.0, f64::NAN, &[]),
                part(SAMPLE_COUNT, 4.0, f64::NAN, &[]),
            ],
        ),
        family(UNTYPED, "up.time", None, vec![value(-0.0, &[])]),
        family(
            FAMILY_COUNTER,
            "requests-total",
            Some("second"),
            vec![value(2.0, &[("code", "404")])],
        ),
        family(9, "odd", None, vec![value(0.1, &[("9k", "v")])]),
    ]
}

#[test]
fn the_metrics_scope_of_every_kind_role_and_number_is_pinned() {
    assert_eq!(
        scrape(SCOPE_METRICS, &every_kind()),
        "# HELP requests_total second\n\
         # TYPE requests_total counter\n\
         requests_total{code=\"200\"} 1000000000000000000000\n\
         requests_total{code=\"404\"} 2\n\
         requests_total{code=\"500\"} 7\n\
         \n\
         # HELP temp Temp\n\
         # TYPE temp gauge\n\
         temp{room=\"a\\\"b\\\\c\\nd\"} NaN\n\
         temp{room=\"m\"} +Inf\n\
         temp{room=\"x\"} -Inf\n\
         \n\
         # HELP lat_seconds Latency\\nin seconds\n\
         # TYPE lat_seconds histogram\n\
         lat_seconds_bucket{pool=\"a\",le=\"0.5\"} 0\n\
         lat_seconds_bucket{pool=\"a\",le=\"+Inf\"} 2\n\
         lat_seconds_sum{pool=\"a\"} 0.25\n\
         lat_seconds_count{pool=\"a\"} 2\n\
         lat_seconds_bucket{pool=\"b\",le=\"0.5\"} 1\n\
         lat_seconds_bucket{pool=\"b\",le=\"+Inf\"} 3\n\
         lat_seconds_sum{pool=\"b\"} 1.5\n\
         lat_seconds_count{pool=\"b\"} 3\n\
         \n\
         # TYPE rt summary\n\
         rt{quantile=\"0.5\"} 0.25\n\
         rt{quantile=\"0.99\"} 0.75\n\
         rt_sum 10\n\
         rt_count 4\n\
         \n\
         # TYPE odd untyped\n\
         odd{_k=\"v\"} 0.1\n\
         \n\
         # TYPE up_time untyped\n\
         up_time -0\n\
         \n"
    );
}

#[test]
fn the_hooks_scope_of_every_kind_role_and_number_is_pinned() {
    assert_eq!(
        scrape(SCOPE_HOOKS, &every_kind()),
        "# HELP lat_seconds Latency\\nin seconds\n\
         # TYPE lat_seconds histogram\n\
         lat_seconds_bucket{pool=\"b\",le=\"0.5\"} 1\n\
         lat_seconds_bucket{pool=\"b\",le=\"+Inf\"} 3\n\
         lat_seconds_sum{pool=\"b\"} 1.5\n\
         lat_seconds_count{pool=\"b\"} 3\n\
         lat_seconds_bucket{pool=\"a\",le=\"0.5\"} 0\n\
         lat_seconds_bucket{pool=\"a\",le=\"+Inf\"} 2\n\
         lat_seconds_sum{pool=\"a\"} 0.25\n\
         lat_seconds_count{pool=\"a\"} 2\n\
         # TYPE odd untyped\n\
         odd{_k=\"v\"} 0.1\n\
         # HELP requests_total second\n\
         # TYPE requests_total counter\n\
         requests_total{code=\"500\"} 7\n\
         requests_total{code=\"200\"} 1000000000000000000000\n\
         requests_total{code=\"404\"} 2\n\
         # TYPE rt summary\n\
         rt{quantile=\"0.5\"} 0.25\n\
         rt{quantile=\"0.99\"} 0.75\n\
         rt_sum 10\n\
         rt_count 4\n\
         # HELP temp Temp\n\
         # TYPE temp gauge\n\
         temp{room=\"a\\\"b\\\\c\\nd\"} NaN\n\
         temp{room=\"x\"} -Inf\n\
         temp{room=\"m\"} +Inf\n\
         # TYPE up_time untyped\n\
         up_time -0\n"
    );
}

#[test]
fn texts_that_are_not_utf8_are_pinned() {
    let families = [Family {
        kind: FAMILY_GAUGE,
        name: b"g\xffx",
        help: Some(b"h\xff"),
        samples: vec![
            Sample {
                role: SAMPLE_VALUE,
                value: 1.0,
                bound: f64::NAN,
                labels: vec![("k", b"\xfe\"")],
            },
            value(2.0, &[("k", "z")]),
        ],
    }];
    assert_eq!(
        scrape(SCOPE_METRICS, &families),
        "# HELP g_x h\u{fffd}\n\
         # TYPE g_x gauge\n\
         g_x{k=\"z\"} 2\n\
         g_x{k=\"\u{fffd}\\\"\"} 1\n\
         \n"
    );
    assert_eq!(
        scrape(SCOPE_HOOKS, &families),
        "# HELP g_x h\u{fffd}\n\
         # TYPE g_x gauge\n\
         g_x{k=\"\u{fffd}\\\"\"} 1\n\
         g_x{k=\"z\"} 2\n"
    );
}

fn refused(families: &[Family<'_>]) -> [(u32, String); 2] {
    [SCOPE_METRICS, SCOPE_HOOKS].map(|scope| {
        let Err(fail) = render(scope, families) else {
            panic!("scope {scope} rendered")
        };
        (fail.code(), fail.text().to_string())
    })
}

#[test]
fn snapshots_no_parser_reads_as_one_exposition_are_refused_invalid() {
    let cases: Vec<(Vec<Family<'_>>, &str)> = vec![
        (
            vec![family(
                FAMILY_GAUGE,
                "g",
                None,
                vec![part(SAMPLE_BUCKET, 1.0, f64::INFINITY, &[])],
            )],
            "a metric sample has a role its family's kind does not hold",
        ),
        (
            vec![family(FAMILY_HISTOGRAM, "h", None, vec![value(1.0, &[])])],
            "a metric sample has a role its family's kind does not hold",
        ),
        (
            vec![family(
                FAMILY_HISTOGRAM,
                "h",
                None,
                vec![part(SAMPLE_BUCKET, 1.0, f64::INFINITY, &[("le", "user")])],
            )],
            "a metric sample carries the label its family's kind writes itself",
        ),
        (
            vec![family(
                FAMILY_SUMMARY,
                "s",
                None,
                vec![part(SAMPLE_COUNT, 1.0, f64::NAN, &[("quantile", "user")])],
            )],
            "a metric sample carries the label its family's kind writes itself",
        ),
        (
            vec![family(
                FAMILY_GAUGE,
                "g",
                None,
                vec![value(1.0, &[("a.b", "1"), ("a_b", "2")])],
            )],
            "a metric sample has two labels of one name",
        ),
        (
            vec![family(
                FAMILY_GAUGE,
                "g",
                None,
                vec![value(1.0, &[("", "1")])],
            )],
            "a metric label key is empty",
        ),
        (
            vec![family(FAMILY_GAUGE, "", None, vec![value(1.0, &[])])],
            "a metric family name is empty",
        ),
        (
            vec![
                family(FAMILY_COUNTER, "a.b", None, vec![value(1.0, &[])]),
                family(FAMILY_GAUGE, "a_b", None, vec![value(2.0, &[])]),
            ],
            "metric families of different kinds share one name",
        ),
        (
            vec![
                family(FAMILY_HISTOGRAM, "d", None, vec![]),
                family(FAMILY_SUMMARY, "d", None, vec![]),
            ],
            "metric families of different kinds share one name",
        ),
        (
            vec![
                family(FAMILY_COUNTER, "a.b", None, vec![value(1.0, &[("x", "1")])]),
                family(FAMILY_COUNTER, "a-b", None, vec![value(3.0, &[("x", "1")])]),
            ],
            "two metric samples share one name and label set",
        ),
        (
            vec![family(
                FAMILY_GAUGE,
                "g",
                None,
                vec![
                    value(1.0, &[("a", "1"), ("b", "2")]),
                    value(2.0, &[("b", "2"), ("a", "1")]),
                ],
            )],
            "two metric samples share one name and label set",
        ),
        (
            vec![family(
                FAMILY_HISTOGRAM,
                "h",
                None,
                vec![
                    part(SAMPLE_BUCKET, 1.0, 1.0, &[]),
                    part(SAMPLE_BUCKET, 2.0, 0.5, &[]),
                    part(SAMPLE_BUCKET, 3.0, f64::INFINITY, &[]),
                    part(SAMPLE_COUNT, 3.0, f64::NAN, &[]),
                ],
            )],
            "a histogram's buckets are not ascending, cumulative and closed by +Inf holding its count",
        ),
        (
            vec![family(
                FAMILY_HISTOGRAM,
                "h",
                None,
                vec![
                    part(SAMPLE_BUCKET, 2.0, 0.5, &[]),
                    part(SAMPLE_BUCKET, 1.0, f64::INFINITY, &[]),
                    part(SAMPLE_COUNT, 1.0, f64::NAN, &[]),
                ],
            )],
            "a histogram's buckets are not ascending, cumulative and closed by +Inf holding its count",
        ),
        (
            vec![family(
                FAMILY_HISTOGRAM,
                "h",
                None,
                vec![part(SAMPLE_BUCKET, 1.0, 1.0, &[])],
            )],
            "a histogram's buckets are not ascending, cumulative and closed by +Inf holding its count",
        ),
        (
            vec![family(
                FAMILY_HISTOGRAM,
                "h",
                None,
                vec![
                    part(SAMPLE_BUCKET, 3.0, f64::INFINITY, &[]),
                    part(SAMPLE_COUNT, 4.0, f64::NAN, &[]),
                ],
            )],
            "a histogram's buckets are not ascending, cumulative and closed by +Inf holding its count",
        ),
        (
            vec![family(
                FAMILY_HISTOGRAM,
                "h",
                None,
                vec![
                    part(SAMPLE_BUCKET, 1.0, f64::INFINITY, &[]),
                    part(SAMPLE_BUCKET, 1.0, f64::INFINITY, &[]),
                ],
            )],
            "two metric samples share one name and label set",
        ),
        (
            vec![family(
                FAMILY_SUMMARY,
                "s",
                None,
                vec![part(SAMPLE_QUANTILE, 1.0, 1.5, &[])],
            )],
            "a summary's quantiles are not ascending between 0 and 1",
        ),
        (
            vec![family(
                FAMILY_SUMMARY,
                "s",
                None,
                vec![
                    part(SAMPLE_QUANTILE, 1.0, 0.9, &[]),
                    part(SAMPLE_QUANTILE, 1.0, 0.5, &[]),
                ],
            )],
            "a summary's quantiles are not ascending between 0 and 1",
        ),
        (
            vec![family(
                FAMILY_SUMMARY,
                "s",
                None,
                vec![
                    part(SAMPLE_SUM, 1.0, f64::NAN, &[]),
                    part(SAMPLE_SUM, 2.0, f64::NAN, &[]),
                ],
            )],
            "two metric samples share one name and label set",
        ),
        (
            vec![family(
                FAMILY_HISTOGRAM,
                "h",
                None,
                vec![part(SAMPLE_COUNT, 1.0, f64::NAN, &[])],
            )],
            "a histogram's buckets are not ascending, cumulative and closed by +Inf holding its count",
        ),
        (
            vec![family(
                FAMILY_HISTOGRAM,
                "h",
                None,
                vec![part(SAMPLE_BUCKET, 1.0, f64::INFINITY, &[])],
            )],
            "a histogram's buckets are not ascending, cumulative and closed by +Inf holding its count",
        ),
        (
            vec![family(
                FAMILY_HISTOGRAM,
                "h",
                None,
                vec![
                    part(SAMPLE_BUCKET, -1.0, f64::INFINITY, &[]),
                    part(SAMPLE_COUNT, -1.0, f64::NAN, &[]),
                ],
            )],
            "a histogram's buckets are not ascending, cumulative and closed by +Inf holding its count",
        ),
        (
            vec![family(
                FAMILY_HISTOGRAM,
                "h",
                None,
                vec![
                    part(SAMPLE_BUCKET, -1.0, 0.5, &[]),
                    part(SAMPLE_BUCKET, 1.0, f64::INFINITY, &[]),
                    part(SAMPLE_COUNT, 1.0, f64::NAN, &[]),
                ],
            )],
            "a histogram's buckets are not ascending, cumulative and closed by +Inf holding its count",
        ),
        (
            vec![family(
                FAMILY_HISTOGRAM,
                "h",
                None,
                vec![
                    part(SAMPLE_BUCKET, f64::NAN, 0.5, &[]),
                    part(SAMPLE_BUCKET, 1.0, f64::INFINITY, &[]),
                    part(SAMPLE_COUNT, 1.0, f64::NAN, &[]),
                ],
            )],
            "a histogram's buckets are not ascending, cumulative and closed by +Inf holding its count",
        ),
        (
            vec![family(
                FAMILY_HISTOGRAM,
                "h",
                None,
                vec![
                    part(SAMPLE_BUCKET, 0.0, f64::NAN, &[]),
                    part(SAMPLE_BUCKET, 1.0, f64::INFINITY, &[]),
                    part(SAMPLE_COUNT, 1.0, f64::NAN, &[]),
                ],
            )],
            "a histogram's buckets are not ascending, cumulative and closed by +Inf holding its count",
        ),
        (
            vec![family(
                FAMILY_SUMMARY,
                "s",
                None,
                vec![part(SAMPLE_COUNT, 1.5, f64::NAN, &[])],
            )],
            "a summary's count must be a non-negative integer",
        ),
        (
            vec![family(
                FAMILY_SUMMARY,
                "s",
                None,
                vec![part(SAMPLE_COUNT, -1.0, f64::NAN, &[])],
            )],
            "a summary's count must be a non-negative integer",
        ),
        (
            vec![family(
                FAMILY_SUMMARY,
                "s",
                None,
                vec![part(SAMPLE_COUNT, 18_446_744_073_709_551_616.0, f64::NAN, &[])],
            )],
            "a summary's count must be a non-negative integer",
        ),
    ];
    for (families, words) in cases {
        let expected = (R_INVALID, words.to_string());
        assert_eq!(refused(&families), [expected.clone(), expected], "{words}");
    }
}

#[test]
fn a_summary_count_just_below_two_to_the_sixty_fourth_renders() {
    let count = 18_446_744_073_709_551_616.0_f64.next_down();
    let families = [family(
        FAMILY_SUMMARY,
        "s",
        None,
        vec![part(SAMPLE_COUNT, count, f64::NAN, &[])],
    )];
    assert_eq!(
        scrape(SCOPE_HOOKS, &families),
        "# TYPE s summary\ns_count 18446744073709550000\n"
    );
}

#[test]
fn an_empty_help_is_no_help() {
    let families = [
        family(FAMILY_COUNTER, "a.b", Some(""), vec![value(1.0, &[])]),
        family(
            FAMILY_COUNTER,
            "a-b",
            Some("second"),
            vec![value(2.0, &[("x", "1")])],
        ),
        family(FAMILY_GAUGE, "g", Some(""), vec![value(1.0, &[])]),
    ];
    assert_eq!(
        scrape(SCOPE_METRICS, &families),
        "# HELP a_b second\n\
         # TYPE a_b counter\n\
         a_b 1\n\
         a_b{x=\"1\"} 2\n\
         \n\
         # TYPE g gauge\n\
         g 1\n\
         \n"
    );
    assert_eq!(
        scrape(SCOPE_HOOKS, &families),
        "# HELP a_b second\n\
         # TYPE a_b counter\n\
         a_b 1\n\
         a_b{x=\"1\"} 2\n\
         # TYPE g gauge\n\
         g 1\n"
    );
}

fn numbers() -> Vec<(f64, String)> {
    let mut table: Vec<(f64, String)> = [
        (0.0, "0"),
        (-0.0, "-0"),
        (1.0, "1"),
        (-2.0, "-2"),
        (0.5, "0.5"),
        (0.1, "0.1"),
        (0.99, "0.99"),
        (123_456_789.125, "123456789.125"),
        (1e21, "1000000000000000000000"),
        (1.5e-7, "0.00000015"),
        (18_446_744_073_709_551_615.0, "18446744073709552000"),
        (1e300, "1e300"),
        (f64::from_bits(1), "5e-324"),
        (f64::NAN, "NaN"),
        (f64::INFINITY, "+Inf"),
        (f64::NEG_INFINITY, "-Inf"),
    ]
    .into_iter()
    .map(|(v, text)| (v, text.to_string()))
    .collect();
    table.push((f64::MAX, "1.7976931348623157e308".to_string()));
    table.push((f64::MIN_POSITIVE, "2.2250738585072014e-308".to_string()));
    table
}

#[test]
fn every_number_is_spelled_as_a_scrape_reads_it() {
    for (v, text) in numbers() {
        let (bound, quantile) = if (0.0..=1.0).contains(&v) {
            (v, text.as_str())
        } else {
            (0.5, "0.5")
        };
        let families = [family(
            FAMILY_SUMMARY,
            "n",
            None,
            vec![part(SAMPLE_QUANTILE, v, bound, &[])],
        )];
        assert_eq!(
            scrape(SCOPE_HOOKS, &families),
            format!("# TYPE n summary\nn{{quantile=\"{quantile}\"}} {text}\n"),
            "{v:?}"
        );
    }
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn declared(families: &[Family<'_>], numbers: &[(f64, String)]) -> Vec<MetricFamily> {
    let spelled = |v: f64| {
        let found = numbers.iter().find(|(n, _)| n.to_bits() == v.to_bits());
        found.expect("a number of the table").1.clone()
    };
    families
        .iter()
        .map(|f| MetricFamily {
            name: lossy(f.name),
            kind: match f.kind {
                FAMILY_COUNTER => "counter",
                FAMILY_GAUGE => "gauge",
                FAMILY_HISTOGRAM => "histogram",
                FAMILY_SUMMARY => "summary",
                _ => "untyped",
            }
            .to_string(),
            help: f.help.filter(|help| !help.is_empty()).map(lossy),
            samples: f
                .samples
                .iter()
                .map(|s| {
                    let (suffix, bound) = match s.role {
                        SAMPLE_BUCKET => ("_bucket", Some("le")),
                        SAMPLE_QUANTILE => ("", Some("quantile")),
                        SAMPLE_SUM => ("_sum", None),
                        SAMPLE_COUNT => ("_count", None),
                        _ => ("", None),
                    };
                    MetricSample {
                        name: lossy(f.name) + suffix,
                        labels: s
                            .labels
                            .iter()
                            .map(|(k, v)| ((*k).to_string(), lossy(v)))
                            .collect(),
                        bound: bound.map(|key| (key.to_string(), spelled(s.bound))),
                        value: spelled(s.value),
                    }
                })
                .collect(),
        })
        .collect()
}

fn same(families: &[Family<'_>], numbers: &[(f64, String)]) {
    let model = declared(families, numbers);
    for (scope, reference) in [
        (SCOPE_METRICS, reference_render::render_owned(&model)),
        (SCOPE_HOOKS, reference_render::render_hooks_owned(&model)),
    ] {
        let result = render(scope, families);
        let actual = result.as_ref().map(|body| {
            assert_eq!(
                body.capacity(),
                body.len(),
                "scope {scope} not exactly sized"
            );
            std::str::from_utf8(body.as_slice()).expect("the exposition is text")
        });
        assert_eq!(
            actual.map_err(|fail| fail.code()),
            reference.as_deref().ok_or(R_INVALID),
            "scope {scope} differs for {model:?}"
        );
    }
}

#[test]
fn edge_cases_render_as_the_reference_renders_them() {
    let numbers = numbers();
    same(&[], &numbers);
    same(&[family(FAMILY_COUNTER, "empty", None, vec![])], &numbers);
    same(
        &[
            family(
                FAMILY_GAUGE,
                "9bad-name.x",
                Some("line\nbreak \\ and \"quotes\""),
                vec![value(
                    1.0,
                    &[("bad key", "v\"q\\\nz"), ("ok:colon", "é"), ("_ok", "")],
                )],
            ),
            family(
                FAMILY_COUNTER,
                "ünï:cödé",
                None,
                vec![value(f64::INFINITY, &[])],
            ),
        ],
        &numbers,
    );
    same(
        &[
            family(FAMILY_COUNTER, "a.b", None, vec![value(1.0, &[("x", "2")])]),
            family(
                FAMILY_COUNTER,
                "a-b",
                Some("second"),
                vec![value(-2.0, &[("x", "1")]), value(0.1, &[("x", "3")])],
            ),
            family(
                FAMILY_COUNTER,
                "a-b",
                Some("third"),
                vec![value(0.99, &[("x", "4")])],
            ),
            family(
                FAMILY_GAUGE,
                "other",
                Some("other kind"),
                vec![value(0.5, &[])],
            ),
        ],
        &numbers,
    );
    same(
        &[
            family(
                FAMILY_HISTOGRAM,
                "h",
                Some("h"),
                vec![
                    part(SAMPLE_BUCKET, 1.0, f64::INFINITY, &[("p", "b")]),
                    part(SAMPLE_COUNT, 1.0, f64::NAN, &[("p", "b")]),
                    part(SAMPLE_BUCKET, 0.5, 1.0, &[("p", "a")]),
                    part(SAMPLE_BUCKET, 1.0, f64::INFINITY, &[("quantile", "z")]),
                    part(SAMPLE_COUNT, 1.0, f64::NAN, &[("quantile", "z")]),
                    part(SAMPLE_BUCKET, 1e21, f64::INFINITY, &[("p", "a")]),
                    part(SAMPLE_SUM, 0.1, f64::NAN, &[("p", "a")]),
                    part(SAMPLE_COUNT, 1e21, f64::NAN, &[("p", "a")]),
                ],
            ),
            family(
                FAMILY_SUMMARY,
                "s",
                None,
                vec![
                    part(SAMPLE_QUANTILE, 1.0, 0.5, &[("p", "b")]),
                    part(SAMPLE_QUANTILE, -2.0, 0.99, &[("p", "a")]),
                    part(SAMPLE_QUANTILE, 0.5, 0.5, &[("le", "x")]),
                    part(SAMPLE_COUNT, 1.0, f64::NAN, &[("p", "a")]),
                ],
            ),
            family(
                UNTYPED,
                "u",
                None,
                vec![value(1.0, &[("b", "1")]), value(-2.0, &[("a", "1")])],
            ),
        ],
        &numbers,
    );
    same(
        &[family(
            FAMILY_GAUGE,
            "p",
            None,
            vec![
                value(1.0, &[("a", "1"), ("b", "1")]),
                value(-2.0, &[("a", "1")]),
                value(0.5, &[]),
            ],
        )],
        &numbers,
    );
}

#[test]
fn many_families_tying_on_rank_keep_the_order_handed() {
    let helps: Vec<String> = (0..24).map(|i| format!("help {i}")).collect();
    let families: Vec<Family<'_>> = helps
        .iter()
        .map(String::as_str)
        .map(|help| {
            family(
                FAMILY_COUNTER,
                "t",
                Some(help),
                vec![value(1.0, &[("id", help)])],
            )
        })
        .collect();
    same(&families, &numbers());
}

struct Lcg(u64);

impl Lcg {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as usize) % n
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.next(from.len())]
    }
}

/// Family names and the kind each is given, so names that normalize alike share one kind.
const NAMED: &[(&[u8], u32)] = &[
    (b"a", FAMILY_HISTOGRAM),
    (b"b", FAMILY_SUMMARY),
    (b"a.b", FAMILY_COUNTER),
    (b"a_b", FAMILY_COUNTER),
    (b"a-b", FAMILY_COUNTER),
    (b"9z", FAMILY_GAUGE),
    (b"z:1", UNTYPED),
    ("é".as_bytes(), FAMILY_HISTOGRAM),
    (b"c_total", FAMILY_COUNTER),
    (b"bad\xffname", 9),
    (b"x y", FAMILY_HISTOGRAM),
    (b"x\ny", FAMILY_HISTOGRAM),
    (b"x{y}", FAMILY_SUMMARY),
];
const KINDS: &[u32] = &[
    FAMILY_COUNTER,
    FAMILY_GAUGE,
    FAMILY_HISTOGRAM,
    FAMILY_SUMMARY,
    UNTYPED,
    9,
];
const ROLES: &[u32] = &[
    SAMPLE_VALUE,
    SAMPLE_BUCKET,
    SAMPLE_QUANTILE,
    SAMPLE_SUM,
    SAMPLE_COUNT,
];
/// The two labels a distribution writes itself come first. Any three neighbours normalize apart.
const KEYS: &[&str] = &[
    "le", "quantile", "pool", "code", "a b", "_", "k9", "9k", "a:b", "é", "k\n", "k=\"",
];
const LABEL_VALUES: &[&[u8]] = &[
    b"",
    b"1",
    b"a\"b",
    b"c\\d",
    b"e\nf",
    "ü".as_bytes(),
    b"0.5",
    b"+Inf",
    b"\xff\xfe",
    b"q\xffr\"s",
];
/// One per series of a snapshot (at most 5 families of 3), out of order.
const IDS: [&[u8]; 16] = [
    b"7", b"e", b"5", b"c", b"3", b"a", b"1", b"8", b"f", b"6", b"d", b"4", b"b", b"2", b"9", b"0",
];
const HELPS: &[Option<&[u8]>] = &[
    None,
    Some(b"plain"),
    Some(b"two\nlines"),
    Some(b"back\\slash"),
    Some(b"\"quoted\""),
    Some(b"bad\xffhelp"),
    Some(b""),
];
/// Ascending entries of `numbers()`, for bucket bounds and cumulative counts.
const CLIMB: [f64; 9] = [
    0.0,
    1.5e-7,
    0.1,
    0.5,
    0.99,
    1.0,
    123_456_789.125,
    1e21,
    1e300,
];
const QUANTILES: [f64; 5] = [0.0, 0.1, 0.5, 0.99, 1.0];

/// The samples of one well-formed series of `kind`, without labels.
fn generated_series(rng: &mut Lcg, kind: u32, any: &[f64]) -> Vec<Sample<'static>> {
    let mut out = Vec::new();
    match kind {
        FAMILY_HISTOGRAM => {
            let (finite, bound, held) = (rng.next(4), rng.next(5), rng.next(5));
            for i in 0..finite {
                out.push(part(SAMPLE_BUCKET, CLIMB[held + i], CLIMB[bound + i], &[]));
            }
            let all = CLIMB[held + finite];
            out.push(part(SAMPLE_BUCKET, all, f64::INFINITY, &[]));
            out.push(part(SAMPLE_SUM, rng.pick(any), f64::NAN, &[]));
            out.push(part(SAMPLE_COUNT, all, f64::NAN, &[]));
        }
        FAMILY_SUMMARY => {
            let (quantiles, first) = (rng.next(4), rng.next(2));
            for i in 0..quantiles {
                let value = rng.pick(any);
                out.push(part(SAMPLE_QUANTILE, value, QUANTILES[first + i], &[]));
            }
            out.push(part(SAMPLE_SUM, rng.pick(any), f64::NAN, &[]));
            let count = rng.pick(&[0.0, -0.0, 1.0]);
            out.push(part(SAMPLE_COUNT, count, f64::NAN, &[]));
        }
        _ => out.push(part(SAMPLE_VALUE, rng.pick(any), f64::NAN, &[])),
    }
    out
}

/// A family whose samples fit its kind, apart from a small rate of faults. `series` counts the
/// snapshot's series.
fn generated_family(rng: &mut Lcg, any: &[f64], series: &mut usize) -> Family<'static> {
    let (mut name, mut kind) = rng.pick(NAMED);
    if rng.next(24) == 0 {
        kind = rng.pick(KINDS);
    }
    if rng.next(40) == 0 {
        name = b"";
    }
    let help = rng.pick(HELPS);
    let distribution = matches!(kind, FAMILY_HISTOGRAM | FAMILY_SUMMARY);
    let keys = if distribution && rng.next(16) != 0 {
        &KEYS[2..]
    } else {
        KEYS
    };
    let mut all = Vec::new();
    for _ in 0..rng.next(4) {
        let first = rng.next(keys.len());
        let mut labels: Vec<(&'static str, &'static [u8])> = (0..rng.next(4))
            .map(|i| (keys[(first + i) % keys.len()], rng.pick(LABEL_VALUES)))
            .collect();
        if rng.next(8) != 0 {
            labels.push(("id", IDS[*series]));
        }
        *series += 1;
        let mut samples = generated_series(rng, kind, any);
        for sample in &mut samples {
            sample.labels.clone_from(&labels);
            if rng.next(60) == 0 {
                sample.role = rng.pick(ROLES);
            }
            if rng.next(60) == 0 {
                sample.value = rng.pick(any);
            }
            if rng.next(60) == 0 {
                sample.bound = rng.pick(any);
            }
        }
        all.push(samples.into_iter());
    }
    // One series after another, or their samples interleaved.
    let mut samples = Vec::new();
    if rng.next(2) == 0 {
        samples.extend(all.into_iter().flatten());
    } else {
        loop {
            let before = samples.len();
            samples.extend(all.iter_mut().filter_map(Iterator::next));
            if samples.len() == before {
                break;
            }
        }
    }
    Family {
        kind,
        name,
        help,
        samples,
    }
}

#[test]
fn a_generated_sweep_renders_as_the_reference_renders_it() {
    let numbers = numbers();
    let any: Vec<f64> = numbers.iter().map(|(v, _)| *v).collect();
    let mut rng = Lcg(0x5eed);
    let (mut refused, mut several, mut histograms) = (0, 0, 0);
    for _ in 0..800 {
        let mut series = 0;
        let families: Vec<Family<'_>> = (0..rng.next(6))
            .map(|_| generated_family(&mut rng, &any, &mut series))
            .collect();
        same(&families, &numbers);
        if render(SCOPE_METRICS, &families).is_err() {
            refused += 1;
            continue;
        }
        if families.iter().map(|f| f.samples.len()).sum::<usize>() > 1 {
            several += 1;
        }
        if families
            .iter()
            .any(|f| f.kind == FAMILY_HISTOGRAM && !f.samples.is_empty())
        {
            histograms += 1;
        }
    }
    assert!(
        refused >= 50 && several >= 200 && histograms >= 80,
        "the sweep covers too little: {refused} refused, {several} rendered with several samples, \
         {histograms} rendered with a histogram"
    );
}

#[test]
fn it_renders_the_snapshot_into_the_exposition() {
    let families = [
        family(
            FAMILY_SUMMARY,
            "busbar_request_duration_seconds",
            None,
            vec![
                part(SAMPLE_QUANTILE, 0.0125, 0.5, &[]),
                part(SAMPLE_SUM, 0.05, f64::NAN, &[]),
                part(SAMPLE_COUNT, 4.0, f64::NAN, &[]),
            ],
        ),
        family(
            FAMILY_COUNTER,
            "busbar_requests_total",
            Some("requests served"),
            vec![value(3.0, &[("pool", "a\"b"), ("outcome", "ok")])],
        ),
    ];
    assert_eq!(
        scrape(SCOPE_METRICS, &families),
        "# HELP busbar_requests_total requests served\n\
         # TYPE busbar_requests_total counter\n\
         busbar_requests_total{pool=\"a\\\"b\",outcome=\"ok\"} 3\n\
         \n\
         # TYPE busbar_request_duration_seconds summary\n\
         busbar_request_duration_seconds{quantile=\"0.5\"} 0.0125\n\
         busbar_request_duration_seconds_sum 0.05\n\
         busbar_request_duration_seconds_count 4\n\
         \n"
    );
    assert_eq!(
        scrape(SCOPE_METRICS, &[]),
        "",
        "an empty recorder renders nothing"
    );
}

type Seeded = foldhash::fast::FixedState;

const POOLS: [&str; 8] = [
    "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel",
];
const TOTALS: [&str; 12] = [
    "busbar_family_00_total",
    "busbar_family_01_total",
    "busbar_family_02_total",
    "busbar_family_03_total",
    "busbar_family_04_total",
    "busbar_family_05_total",
    "busbar_family_06_total",
    "busbar_family_07_total",
    "busbar_family_08_total",
    "busbar_family_09_total",
    "busbar_family_10_total",
    "busbar_family_11_total",
];
const LATENCY: &str = "busbar_latency_seconds";
const ZULU: &str = "busbar_zulu_total";

fn snapshot_under(seed: u64) -> Vec<Family<'static>> {
    type Series = std::collections::HashMap<&'static str, Vec<Sample<'static>>, Seeded>;
    let mut families: std::collections::HashMap<&str, (u32, Series), Seeded> =
        std::collections::HashMap::with_hasher(Seeded::with_seed(seed));
    for (i, name) in (0u64..).zip(TOTALS) {
        let mut series = Series::with_hasher(Seeded::with_seed(seed ^ i));
        for pool in POOLS {
            series.insert(pool, vec![value(1.0, &[("pool", pool)])]);
        }
        families.insert(name, (FAMILY_COUNTER, series));
    }
    let mut series = Series::with_hasher(Seeded::with_seed(seed.rotate_left(7)));
    for pool in POOLS {
        let l: &[(&str, &str)] = &[("pool", pool)];
        series.insert(
            pool,
            vec![
                part(SAMPLE_BUCKET, 1.0, 0.5, l),
                part(SAMPLE_BUCKET, 2.0, 1.0, l),
                part(SAMPLE_BUCKET, 3.0, f64::INFINITY, l),
                part(SAMPLE_SUM, 1.75, f64::NAN, l),
                part(SAMPLE_COUNT, 3.0, f64::NAN, l),
            ],
        );
    }
    families.insert(LATENCY, (FAMILY_HISTOGRAM, series));
    let mut series = Series::with_hasher(Seeded::with_seed(seed));
    series.insert("alpha", vec![value(1.0, &[("pool", "alpha")])]);
    families.insert(ZULU, (FAMILY_COUNTER, series));
    families
        .into_iter()
        .map(|(name, (kind, series))| Family {
            kind,
            name: name.as_bytes(),
            help: None,
            samples: series.into_values().flatten().collect(),
        })
        .collect()
}

#[test]
fn the_same_snapshot_under_two_hash_seeds_renders_identical_bytes() {
    let (one, two) = (snapshot_under(1), snapshot_under(2));
    assert_ne!(
        scrape(SCOPE_HOOKS, &one),
        scrape(SCOPE_HOOKS, &two),
        "RED arm: the two seeds must hand the snapshot over in different orders"
    );
    let (a, b) = (scrape(SCOPE_METRICS, &one), scrape(SCOPE_METRICS, &two));
    assert_eq!(
        a, b,
        "the rendered exposition depends on the recorder's hash order"
    );

    let lines: Vec<&str> = a.lines().filter(|l| l.starts_with("# TYPE ")).collect();
    let mut expected: Vec<String> = TOTALS
        .iter()
        .chain([&ZULU])
        .map(|name| format!("# TYPE {name} counter"))
        .collect();
    expected.push(format!("# TYPE {LATENCY} histogram"));
    assert_eq!(lines, expected, "families are not kind-then-name ordered");
    assert!(a.starts_with(
        "# TYPE busbar_family_00_total counter\n\
         busbar_family_00_total{pool=\"alpha\"} 1\n\
         busbar_family_00_total{pool=\"bravo\"} 1\n"
    ));
    assert!(a.contains("# TYPE busbar_zulu_total counter\nbusbar_zulu_total{pool=\"alpha\"} 1\n"));
    assert!(a.contains(
        "# TYPE busbar_latency_seconds histogram\n\
         busbar_latency_seconds_bucket{pool=\"alpha\",le=\"0.5\"} 1\n\
         busbar_latency_seconds_bucket{pool=\"alpha\",le=\"1\"} 2\n\
         busbar_latency_seconds_bucket{pool=\"alpha\",le=\"+Inf\"} 3\n\
         busbar_latency_seconds_sum{pool=\"alpha\"} 1.75\n\
         busbar_latency_seconds_count{pool=\"alpha\"} 3\n\
         busbar_latency_seconds_bucket{pool=\"bravo\",le=\"0.5\"} 1\n"
    ));
    assert_eq!(
        a.lines().count(),
        scrape(SCOPE_HOOKS, &one).lines().count() + 14,
        "every line of the snapshot, and a blank line closing each of the 14 families"
    );
}

#[test]
fn a_gauge_renders_between_the_counters_and_the_histograms_whatever_its_name() {
    let families = [
        family(UNTYPED, "busbar_first_untyped", None, vec![value(1.0, &[])]),
        family(
            FAMILY_SUMMARY,
            "busbar_zz_seconds",
            None,
            vec![part(SAMPLE_QUANTILE, 1.0, 0.5, &[])],
        ),
        family(
            FAMILY_HISTOGRAM,
            "busbar_aa_seconds",
            None,
            vec![
                part(SAMPLE_BUCKET, 1.0, f64::INFINITY, &[]),
                part(SAMPLE_COUNT, 1.0, f64::NAN, &[]),
            ],
        ),
        family(FAMILY_GAUGE, "busbar_zz_gauge", None, vec![value(1.0, &[])]),
        family(
            FAMILY_COUNTER,
            "busbar_m_total",
            None,
            vec![value(1.0, &[])],
        ),
    ];
    let out = scrape(SCOPE_METRICS, &families);
    let types: Vec<&str> = out.lines().filter(|l| l.starts_with("# TYPE ")).collect();
    assert_eq!(
        types,
        [
            "# TYPE busbar_m_total counter",
            "# TYPE busbar_zz_gauge gauge",
            "# TYPE busbar_aa_seconds histogram",
            "# TYPE busbar_zz_seconds summary",
            "# TYPE busbar_first_untyped untyped",
        ]
    );
}

#[test]
fn distribution_label_names_remain_ordinary_labels_on_other_families() {
    for (kind, role, label) in [
        (FAMILY_COUNTER, SAMPLE_VALUE, "le"),
        (FAMILY_GAUGE, SAMPLE_VALUE, "le"),
        (FAMILY_GAUGE, SAMPLE_VALUE, "quantile"),
        (UNTYPED, SAMPLE_VALUE, "le"),
        (FAMILY_HISTOGRAM, SAMPLE_COUNT, "quantile"),
        (FAMILY_SUMMARY, SAMPLE_COUNT, "le"),
    ] {
        let fam = |order: [&'static str; 2]| {
            let mut samples: Vec<Sample<'static>> = order
                .into_iter()
                .map(|v| part(role, 1.0, f64::NAN, &[(label, v)]))
                .collect();
            if kind == FAMILY_HISTOGRAM {
                samples.extend(
                    order
                        .into_iter()
                        .map(|v| part(SAMPLE_BUCKET, 1.0, f64::INFINITY, &[(label, v)])),
                );
            }
            family(kind, "m", None, samples)
        };
        let first = scrape(SCOPE_METRICS, &[fam(["z", "a"])]);
        assert_eq!(
            first,
            scrape(SCOPE_METRICS, &[fam(["a", "z"])]),
            "{kind}: {label} identifies distinct series"
        );
        assert!(first.find("=\"a\"").unwrap() < first.find("=\"z\"").unwrap());
    }
}

#[test]
fn wire_series_order_is_owned_by_the_exporter() {
    let samples = [("\n", 19.0), ("\"", 17.0), ("\\", 31.0), ("\\\\", 23.0)]
        .into_iter()
        .map(|(label, v)| value(v, &[("identity", label)]))
        .collect();
    let text = scrape(
        SCOPE_METRICS,
        &[family(FAMILY_COUNTER, "order", None, samples)],
    );
    let values: Vec<_> = text
        .lines()
        .filter(|line| line.starts_with("order{"))
        .map(|line| line.rsplit_once(' ').unwrap().1)
        .collect();
    assert_eq!(values, ["17", "31", "23", "19"]);
}

#[test]
fn raw_metric_text_is_encoded_once_by_the_owner() {
    let families = [family(
        FAMILY_COUNTER,
        "work.items",
        Some("raw\nhelp\\text"),
        vec![value(3.0, &[("9key", "a\"b\\c\nd")])],
    )];
    assert_eq!(
        scrape(SCOPE_METRICS, &families),
        "# HELP work_items raw\\nhelp\\\\text\n# TYPE work_items counter\nwork_items{_key=\"a\\\"b\\\\c\\nd\"} 3\n\n"
    );
}

#[test]
fn normalized_family_names_share_one_header_without_losing_raw_series() {
    let families: Vec<_> = [("work.items", "a", 2.0), ("work-items", "b", 3.0)]
        .into_iter()
        .map(|(name, label, v)| {
            family(
                FAMILY_COUNTER,
                name,
                None,
                vec![value(v, &[("source", label)])],
            )
        })
        .collect();
    assert_eq!(
        scrape(SCOPE_METRICS, &families),
        "# TYPE work_items counter\nwork_items{source=\"a\"} 2\nwork_items{source=\"b\"} 3\n\n"
    );
}

#[test]
fn request_finished_renders_premigration_names_and_labels() {
    for ingress in ["acme", "openai"] {
        let labels: &[(&str, &str)] = &[("ingress_protocol", ingress), ("pool", "tel-parity-pool")];
        let families = [
            family(
                FAMILY_COUNTER,
                "busbar_requests_total",
                None,
                vec![value(
                    1.0,
                    &[
                        ("ingress_protocol", ingress),
                        ("pool", "tel-parity-pool"),
                        ("outcome", "ok"),
                    ],
                )],
            ),
            family(
                FAMILY_SUMMARY,
                "busbar_request_duration_seconds",
                None,
                vec![
                    part(SAMPLE_QUANTILE, 0.005, 0.99, labels),
                    part(SAMPLE_COUNT, 1.0, f64::NAN, labels),
                ],
            ),
        ];
        assert_eq!(
            scrape(SCOPE_METRICS, &families),
            format!(
                "# TYPE busbar_requests_total counter\n\
                 busbar_requests_total{{ingress_protocol=\"{ingress}\",pool=\"tel-parity-pool\",outcome=\"ok\"}} 1\n\
                 \n\
                 # TYPE busbar_request_duration_seconds summary\n\
                 busbar_request_duration_seconds{{ingress_protocol=\"{ingress}\",pool=\"tel-parity-pool\",quantile=\"0.99\"}} 0.005\n\
                 busbar_request_duration_seconds_count{{ingress_protocol=\"{ingress}\",pool=\"tel-parity-pool\"}} 1\n\
                 \n"
            )
        );
    }
}

#[test]
fn hook_families_render_in_the_1_5_5_hook_layout() {
    let families = [
        family(
            FAMILY_COUNTER,
            "zeta_total",
            Some("tokens \\ saved"),
            vec![value(2.0, &[("hook", "b")]), value(1.0, &[("hook", "a")])],
        ),
        family(
            FAMILY_GAUGE,
            "alpha_level",
            None,
            vec![value(0.5, &[("hook", "a"), ("zone", "work")])],
        ),
    ];
    assert_eq!(
        scrape(SCOPE_HOOKS, &families),
        "# TYPE alpha_level gauge\n\
         alpha_level{hook=\"a\",zone=\"work\"} 0.5\n\
         # HELP zeta_total tokens \\\\ saved\n\
         # TYPE zeta_total counter\n\
         zeta_total{hook=\"b\"} 2\n\
         zeta_total{hook=\"a\"} 1\n"
    );
}

#[test]
fn a_hook_counter_renders_with_its_labels_and_verbatim_name() {
    let families = [family(
        FAMILY_COUNTER,
        "units_saved_total",
        Some("units the hook saved"),
        vec![value(42.0, &[("hook", "shrink"), ("zone", "work")])],
    )];
    assert_eq!(
        scrape(SCOPE_HOOKS, &families),
        "# HELP units_saved_total units the hook saved\n\
         # TYPE units_saved_total counter\n\
         units_saved_total{hook=\"shrink\",zone=\"work\"} 42\n"
    );
}

#[test]
fn a_hook_summary_writes_its_quantiles_after_the_labels_handed() {
    let labels: &[(&str, &str)] = &[("hook", "shrink"), ("zone", "work")];
    let families = [family(
        FAMILY_SUMMARY,
        "shrink_latency_us",
        None,
        vec![
            part(SAMPLE_QUANTILE, 18.0, 0.5, labels),
            part(SAMPLE_QUANTILE, 54.0, 0.95, labels),
            part(SAMPLE_QUANTILE, 91.0, 0.99, labels),
            part(SAMPLE_COUNT, 1000.0, f64::NAN, labels),
        ],
    )];
    assert_eq!(
        scrape(SCOPE_HOOKS, &families),
        "# TYPE shrink_latency_us summary\n\
         shrink_latency_us{hook=\"shrink\",zone=\"work\",quantile=\"0.5\"} 18\n\
         shrink_latency_us{hook=\"shrink\",zone=\"work\",quantile=\"0.95\"} 54\n\
         shrink_latency_us{hook=\"shrink\",zone=\"work\",quantile=\"0.99\"} 91\n\
         shrink_latency_us_count{hook=\"shrink\",zone=\"work\"} 1000\n"
    );
}

#[test]
fn a_hook_histogram_keeps_its_kind_and_bucket_order_as_handed() {
    let labels: &[(&str, &str)] = &[("hook", "shrink"), ("zone", "work")];
    let families = [family(
        FAMILY_HISTOGRAM,
        "rewriter_shrinkion_ratio",
        None,
        vec![
            part(SAMPLE_BUCKET, 3.0, 0.5, labels),
            part(SAMPLE_BUCKET, 7.0, 1.0, labels),
            part(SAMPLE_BUCKET, 7.0, f64::INFINITY, labels),
            part(SAMPLE_COUNT, 7.0, f64::NAN, labels),
        ],
    )];
    assert_eq!(
        scrape(SCOPE_HOOKS, &families),
        "# TYPE rewriter_shrinkion_ratio histogram\n\
         rewriter_shrinkion_ratio_bucket{hook=\"shrink\",zone=\"work\",le=\"0.5\"} 3\n\
         rewriter_shrinkion_ratio_bucket{hook=\"shrink\",zone=\"work\",le=\"1\"} 7\n\
         rewriter_shrinkion_ratio_bucket{hook=\"shrink\",zone=\"work\",le=\"+Inf\"} 7\n\
         rewriter_shrinkion_ratio_count{hook=\"shrink\",zone=\"work\"} 7\n",
        "the hook exposition keeps the kind and the bucket order as handed"
    );
}

#[test]
fn two_hooks_of_one_family_share_its_header_and_differ_by_label() {
    let families = [family(
        FAMILY_GAUGE,
        "proxy_compression_ratio_by_strategy",
        None,
        vec![
            value(0.4, &[("hook", "hook_a")]),
            value(0.6, &[("hook", "hook_b")]),
        ],
    )];
    assert_eq!(
        scrape(SCOPE_HOOKS, &families),
        "# TYPE proxy_compression_ratio_by_strategy gauge\n\
         proxy_compression_ratio_by_strategy{hook=\"hook_a\"} 0.4\n\
         proxy_compression_ratio_by_strategy{hook=\"hook_b\"} 0.6\n"
    );
}

#[test]
fn hook_labels_are_written_once_as_handed() {
    let families = [
        family(
            FAMILY_HISTOGRAM,
            "chars_saved_total",
            None,
            vec![
                part(
                    SAMPLE_BUCKET,
                    1.0,
                    1.0,
                    &[("hook", "compress"), ("quantile", "0.5")],
                ),
                part(
                    SAMPLE_BUCKET,
                    3.0,
                    f64::INFINITY,
                    &[("hook", "compress"), ("quantile", "0.5")],
                ),
                part(
                    SAMPLE_COUNT,
                    3.0,
                    f64::NAN,
                    &[("hook", "compress"), ("quantile", "0.5")],
                ),
            ],
        ),
        family(
            UNTYPED,
            "latency_seconds",
            None,
            vec![value(
                2.0,
                &[("hook", "compress"), ("le", "oops"), ("quantile", "0.5")],
            )],
        ),
    ];
    assert_eq!(
        scrape(SCOPE_HOOKS, &families),
        "# TYPE chars_saved_total histogram\n\
         chars_saved_total_bucket{hook=\"compress\",quantile=\"0.5\",le=\"1\"} 1\n\
         chars_saved_total_bucket{hook=\"compress\",quantile=\"0.5\",le=\"+Inf\"} 3\n\
         chars_saved_total_count{hook=\"compress\",quantile=\"0.5\"} 3\n\
         # TYPE latency_seconds untyped\n\
         latency_seconds{hook=\"compress\",le=\"oops\",quantile=\"0.5\"} 2\n",
        "each label is written once, in the order the host handed it"
    );
}

#[test]
fn histogram_bound_cache_eviction_and_hash_collisions_preserve_exact_output() {
    // 37 distinct bounds (> BOUNDS = 32) forces bound-cache hash collisions and evictions.
    let mut numbers: Vec<(f64, String)> = (1..=36).map(|i| (i as f64, i.to_string())).collect();
    numbers.push((f64::INFINITY, "+Inf".to_string()));
    numbers.push((0.0, "0".to_string()));

    let series_samples = |pool: &'static str, count: f64| {
        let labels: &[(&str, &str)] = &[("pool", pool)];
        let mut samples: Vec<Sample<'static>> = (1..=36)
            .map(|i| part(SAMPLE_BUCKET, count.min(i as f64), i as f64, labels))
            .collect();
        samples.push(part(SAMPLE_BUCKET, count, f64::INFINITY, labels));
        samples.push(part(SAMPLE_SUM, 12.0, f64::NAN, labels));
        samples.push(part(SAMPLE_COUNT, count, f64::NAN, labels));
        samples
    };

    let mut samples = series_samples("b", 36.0);
    samples.extend(series_samples("a", 16.0));
    let families = [family(
        FAMILY_HISTOGRAM,
        "many_bounds_seconds",
        Some("histogram with >32 distinct bounds"),
        samples,
    )];
    same(&families, &numbers);
}

#[test]
fn hook_identifiers_sanitize_injection_delimiters_and_controls() {
    let families = [family(
        FAMILY_COUNTER,
        "a\nb#c{d}e=f\"g,h i\r\x7f",
        None,
        vec![value(1.0, &[("k\n}x=\"", "v")])],
    )];
    assert_eq!(
        scrape(SCOPE_HOOKS, &families),
        "# TYPE a_b_c_d_e_f_g_h_i__ counter\n\
         a_b_c_d_e_f_g_h_i__{k__x__=\"v\"} 1\n",
        "control bytes and Prometheus delimiters in hook names/label keys must be rewritten to '_'"
    );
}
