// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The export suite and the migrate suite (IF §14) over this plugin's own header, through the safe test host.
//! `config` is the operator form; a pull exporter keeps the provided `deliver`, so the suite's push arm
//! expects REFUSED R_UNSUPPORTED from it.

use busbar_export_prometheus::PLUGIN;
use busbar_plugin_test::suites::{self, MigrateExpect};
use busbar_plugin_test::FakeNeeds;

const CONFIG: &[u8] = br#"{"buffer_seconds":60,"key_gauge_limit":2000}"#;

#[test]
fn the_export_suite_passes() {
    suites::export(&PLUGIN, CONFIG, FakeNeeds::new());
}

#[test]
fn the_current_bag_migrates_to_itself_with_nothing_written() {
    suites::migrate(
        &PLUGIN,
        CONFIG,
        FakeNeeds::new(),
        MigrateExpect::Settled {
            config: None,
            core_cfg: &[],
        },
    );
}
