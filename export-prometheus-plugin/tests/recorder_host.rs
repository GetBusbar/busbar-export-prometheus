// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Each door declares its own recorder settings, opened as the loader's typed export instance on
//! the safe test host (SDK-SAFE-TEST-HOST), linked and dropped in.

use busbar_contract::export_calls::{ExportCalls, RecorderRequirements};
use busbar_plugin_test::{both, ConnTable, Export, Host};

/// The dropped-in image's library (`busbar-export-prometheus-plugin`'s cdylib).
const LIB: &str = "busbar_export_prometheus_plugin";

#[path = "support/inbound.rs"]
mod inbound;

#[test]
fn both_doors_declare_their_own_recorder_settings() {
    both::<Export>(LIB, busbar_export_prometheus::door, |image, img| {
        for (settings, expected) in [
            (
                br#"{"buffer_seconds":60}"#.as_slice(),
                RecorderRequirements {
                    retention_seconds: 60,
                    key_gauge_limit: 2000,
                },
            ),
            (
                br#"{"buffer_seconds":7,"key_gauge_limit":0}"#.as_slice(),
                RecorderRequirements {
                    retention_seconds: 7,
                    key_gauge_limit: 0,
                },
            ),
        ] {
            let host = Host::new(busbar_contract::services::test_caller_binding());
            let wake = host.dispatcher().conn_waker();
            let host = host.conns(ConnTable::Host(inbound::host(wake, None)));
            let instance = host
                .export(img.clone(), "export.metrics", settings)
                .unwrap_or_else(|e| panic!("{image}: {e:?}"));
            assert_eq!(instance.recorder_requirements(), Some(expected), "{image}");
        }
    });
}
