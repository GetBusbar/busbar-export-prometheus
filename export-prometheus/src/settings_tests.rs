// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The settings bag: `open` and `check` accept the one shape this sink ever read and refuse what
//! they cannot read, in the configuration's own words; the schema the sink publishes accepts what
//! its parser accepts.

#[path = "../../testing/settings/integer_token.rs"]
mod settings_profile;

use busbar_plugin_sdk::typed::refused::R_CONFIG;

use crate::settings::check;

#[test]
fn the_current_shape_is_accepted_with_or_without_the_optional_setting() {
    check(br#"{"buffer_seconds":60,"key_gauge_limit":50}"#).expect("current shape");
    check(br#"{"buffer_seconds":1}"#).expect("buffer_seconds alone");
}

#[test]
fn a_zero_retention_window_is_refused_in_the_words_the_configuration_always_used() {
    let err = check(br#"{"buffer_seconds":0}"#).expect_err("zero retention");
    assert_eq!(err.code(), R_CONFIG);
    assert!(
        err.text().contains("settings.buffer_seconds: 0"),
        "{}",
        err.text()
    );
    assert!(err.text().contains("retains no observations"));
}

#[test]
fn an_unknown_setting_is_refused_and_named() {
    let err = check(br#"{"buffer_seconds":60,"bogus":1}"#).expect_err("unknown field");
    assert_eq!(err.code(), R_CONFIG);
    assert!(err.text().starts_with("settings: "), "{}", err.text());
    assert!(err.text().contains("bogus"), "{}", err.text());
}

#[test]
fn an_unknown_setting_with_control_chars_or_long_name_stays_one_bounded_line() {
    let err =
        check(br#"{"buffer_seconds":60,"x\nERROR forged\r\t":1}"#).expect_err("unknown field");
    assert_eq!(err.code(), R_CONFIG);
    assert!(!err.text().contains('\n'), "{}", err.text());
    assert!(!err.text().contains('\r'), "{}", err.text());
    assert!(!err.text().contains('\t'), "{}", err.text());
    assert!(err.text().contains("\\n"), "{}", err.text());

    let long_key = "k".repeat(1000);
    let bag = format!(r#"{{"buffer_seconds":60,"{long_key}":1}}"#);
    let err = check(bag.as_bytes()).expect_err("long unknown field");
    assert_eq!(err.code(), R_CONFIG);
    assert!(
        err.text().len() <= "settings: ".len() + 256,
        "{}",
        err.text().len()
    );
    assert!(err.text().ends_with("..."), "{}", err.text());

    // Exact 256-byte boundary before truncation + multi-byte boundary safety (L3).
    let exact_key =
        "a".repeat(256 - "unknown field ``, expected `buffer_seconds` or `key_gauge_limit`".len());
    let bag_exact = format!(r#"{{"buffer_seconds":60,"{exact_key}":1}}"#);
    let err_exact = check(bag_exact.as_bytes()).expect_err("exact boundary");
    assert!(err_exact.text().len() <= "settings: ".len() + 256);
}

#[test]
fn a_missing_retention_window_is_refused_and_named() {
    let err = check(br#"{}"#).expect_err("buffer_seconds is required");
    assert_eq!(err.code(), R_CONFIG);
    assert!(err.text().contains("buffer_seconds"), "{}", err.text());
}

#[test]
fn bytes_that_are_not_json_are_refused() {
    for bag in [
        b"buffer_seconds: 60".as_slice(),
        br#"{"buffer_seconds":60,}"#,
        br#"{"buffer_seconds":60}trailing"#,
        b"",
    ] {
        let err = check(bag).expect_err("not JSON");
        assert_eq!(err.code(), R_CONFIG);
        assert!(err.text().starts_with("settings: "), "{}", err.text());
        assert!(!err.text().contains(" at line "), "{}", err.text());
        assert!(!err.text().contains(" column "), "{}", err.text());
        assert!(!err.text().contains('\n'), "{}", err.text());
        assert!(!err.text().contains('\t'), "{}", err.text());
    }
    let err = check(b"buffer_seconds: 60").expect_err("not JSON");
    assert!(!err.text().contains("buffer_seconds"), "{}", err.text());
}

#[test]
fn duplicate_json_keys_are_refused() {
    for (bag, key) in [
        (
            br#"{"buffer_seconds":60,"buffer_seconds":30}"#.as_slice(),
            "buffer_seconds",
        ),
        (
            br#"{"buffer_seconds":60,"key_gauge_limit":10,"key_gauge_limit":20}"#.as_slice(),
            "key_gauge_limit",
        ),
    ] {
        let err = check(bag).expect_err("duplicate key");
        assert_eq!(err.code(), R_CONFIG);
        assert!(err.text().starts_with("settings: "), "{}", err.text());
        assert!(err.text().contains("duplicate field"), "{}", err.text());
        assert!(err.text().contains(key), "{}", err.text());
        assert!(!err.text().contains(" at line "), "{}", err.text());
        assert!(!err.text().contains('\n'), "{}", err.text());
    }
}

/// The refusals read as the configuration's own settings errors always have — one line each,
/// `settings: <serde's words>` (the host names the instance).
#[test]
fn its_settings_refusals_are_the_configurations_words() {
    let refusal = |bag: &[u8]| {
        check(bag)
            .err()
            .map(|fail| fail.text().to_string())
            .into_iter()
            .collect::<Vec<_>>()
    };
    assert!(refusal(br#"{"buffer_seconds":60}"#).is_empty());
    assert!(refusal(br#"{"buffer_seconds":60,"key_gauge_limit":5}"#).is_empty());
    assert_eq!(
        refusal(b"{}"),
        vec!["settings: missing field `buffer_seconds`".to_string()]
    );
    assert_eq!(
        refusal(br#"{"buffer":1,"buffer_seconds":60}"#),
        vec![
            "settings: unknown field `buffer`, expected `buffer_seconds` or \
             `key_gauge_limit`"
                .to_string()
        ]
    );
    assert_eq!(
        refusal(br#"{"buffer_seconds":0}"#),
        vec![
            "the `module: prometheus` export instance sets settings.buffer_seconds: 0, which \
             retains no observations — every scrape would report empty quantiles while still paying \
             the recording cost. Name a positive retention window in seconds, or set \
             telemetry.enabled: false to disable /metrics"
                .to_string()
        ]
    );
    assert_eq!(
        refusal(br#"{"buffer_seconds":"60"}"#),
        vec!["settings: invalid type: string \"60\", expected u64".to_string()]
    );
}

#[test]
fn published_settings_schema_matches_the_operator_parser() {
    let schema = settings_profile::json(crate::SETTINGS_SCHEMA.as_bytes());
    let profile = settings_profile::validator(&schema).unwrap();
    assert_eq!(
        schema["required"],
        settings_profile::json(br#"["buffer_seconds"]"#)
    );
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["properties"]["buffer_seconds"]["minimum"], 1);
    assert_eq!(schema["properties"]["key_gauge_limit"]["default"], 2000);
    // The D_RECORDER declaration states the published default and no other bound.
    assert_eq!(
        schema["properties"]["key_gauge_limit"]["default"],
        crate::RECORDER_KEY_GAUGE_LIMIT
    );
    assert_eq!(crate::RECORDER_RETENTION_S, 0);
    assert_eq!(
        schema["properties"]["buffer_seconds"]["x-busbar-recorder"],
        "retention_seconds"
    );
    assert_eq!(
        schema["properties"]["key_gauge_limit"]["x-busbar-recorder"],
        "key_gauge_limit"
    );
    for (value, accepted) in [
        (r#"{"buffer_seconds":1}"#, true),
        (r#"{"buffer_seconds":18446744073709551615}"#, true),
        (r#"{"buffer_seconds":60,"key_gauge_limit":2000}"#, true),
        (r#"{"buffer_seconds":60,"key_gauge_limit":0}"#, true),
        (
            r#"{"buffer_seconds":60,"key_gauge_limit":18446744073709551615}"#,
            true,
        ),
        ("{}", false),
        ("[1]", false),
        ("[60,2000]", false),
        (r#"{"buffer_seconds":0}"#, false),
        (r#"{"buffer_seconds":"60"}"#, false),
        (r#"{"buffer_seconds":60,"key_gauge_limit":-1}"#, false),
        (r#"{"buffer_seconds":60,"unknown":1}"#, false),
    ] {
        let document = settings_profile::instance(value.as_bytes()).unwrap();
        assert_eq!(profile.is_valid(&document), accepted, "profile: {value}");
        assert_eq!(check(value.as_bytes()).is_ok(), accepted, "native: {value}");
    }
    for dup in [
        r#"{"buffer_seconds":60,"buffer_seconds":30}"#,
        r#"{"buffer_seconds":60,"key_gauge_limit":10,"key_gauge_limit":20}"#,
    ] {
        assert!(
            settings_profile::instance(dup.as_bytes()).is_err(),
            "profile duplicate key: {dup}"
        );
        assert!(
            check(dup.as_bytes()).is_err(),
            "native duplicate key: {dup}"
        );
    }
}

#[test]
fn settings_schema_integer_tokens_match_native_parser() {
    let schema = settings_profile::json(crate::SETTINGS_SCHEMA.as_bytes());
    let profile = settings_profile::validator(&schema).unwrap();
    let standard = settings_profile::standard(&schema).unwrap();
    assert_eq!(schema["x-busbar-settings-profile"], "integer-token-v1");
    for (pointer, template, integer, kind) in [
        (
            r#"/properties/buffer_seconds"#,
            r#"{"buffer_seconds":TOKEN}"#,
            "1",
            "unsigned",
        ),
        (
            r#"/properties/key_gauge_limit"#,
            r#"{"buffer_seconds":60,"key_gauge_limit":TOKEN}"#,
            "1",
            "unsigned",
        ),
    ] {
        assert_eq!(
            schema.pointer(pointer).unwrap()["x-busbar-integer-token"],
            kind
        );
        for (token, accepted) in [
            (integer.to_string(), true),
            (format!("{integer}.0"), false),
            (format!("{integer}e0"), false),
            (format!("{integer}E+0"), false),
        ] {
            let text = template.replace("TOKEN", &token);
            let value = settings_profile::instance(text.as_bytes()).unwrap();
            assert!(
                standard.is_valid(&value),
                "standard mathematical integer: {text}"
            );
            assert_eq!(profile.is_valid(&value), accepted, "profile: {text}");
            assert_eq!(check(text.as_bytes()).is_ok(), accepted, "native: {text}");
        }
        // Do not infer signed negative-zero behavior from a regular expression:
        // the profile must agree with the actual lifecycle parser.
        for token in [
            "null",
            "0",
            "-0",
            "-0.0",
            "0e0",
            "-1",
            "18446744073709551616",
        ] {
            let text = template.replace("TOKEN", token);
            let value = settings_profile::instance(text.as_bytes()).unwrap();
            assert_eq!(
                profile.is_valid(&value),
                check(text.as_bytes()).is_ok(),
                "native sign/range: {text}"
            );
        }
    }
}
