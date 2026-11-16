// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The settings bag and its migration (IF §47, round 31): `open` and `check` accept every shape the plugin
//! ever read, hand back the canonical bag only when it converted one, and refuse what it cannot read.

use busbar_plugin_abi::fail::refused::R_CONFIG;

use crate::migrate::bag;

#[test]
fn the_current_shape_is_canonical_and_asks_for_no_write_back() {
    let read = bag(br#"{"buffer_seconds":60,"key_gauge_limit":50}"#).expect("current shape");
    assert_eq!(read.settings.buffer_seconds, 60);
    assert_eq!(read.settings.key_gauge_limit, 50);
    assert!(read.canonical.is_none(), "nothing was converted");
}

#[test]
fn key_gauge_limit_defaults_to_two_thousand() {
    let read = bag(br#"{"buffer_seconds":1}"#).expect("buffer_seconds alone");
    assert_eq!(read.settings.key_gauge_limit, 2000);
    assert!(read.canonical.is_none());
}

#[test]
fn a_zero_retention_window_is_refused_in_the_words_the_configuration_always_used() {
    let err = bag(br#"{"buffer_seconds":0}"#).expect_err("zero retention");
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
    let err = bag(br#"{"buffer_seconds":60,"bogus":1}"#).expect_err("unknown field");
    assert_eq!(err.code(), R_CONFIG);
    assert!(err.text().starts_with("settings: "), "{}", err.text());
    assert!(err.text().contains("bogus"), "{}", err.text());
}

#[test]
fn a_missing_retention_window_is_refused_and_named() {
    let err = bag(br#"{}"#).expect_err("buffer_seconds is required");
    assert_eq!(err.code(), R_CONFIG);
    assert!(err.text().contains("buffer_seconds"), "{}", err.text());
}

#[test]
fn bytes_that_are_not_json_are_refused() {
    let err = bag(b"buffer_seconds: 60").expect_err("not JSON");
    assert_eq!(err.code(), R_CONFIG);
}
