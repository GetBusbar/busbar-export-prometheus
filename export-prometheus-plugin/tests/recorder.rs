// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The configuration probe's recorder declaration, through the loader's export rows. Each door's
//! own recorder settings run on the safe test host (`recorder_host.rs`); this case needs the
//! loader's registry and export-row probe, which that host does not expose.

use busbar_contract::export_calls::RecorderRequirements;
use busbar_plugin_loader::dispatch::{DispatchConfig, Dispatcher};
use std::sync::Arc;

#[test]
fn configuration_probe_gets_the_declaration_without_a_live_listener() {
    use busbar_plugin_loader::export_axis::ExportRows;
    use busbar_plugin_loader::{LinkedPlugin, PluginRegistry};
    let manifest = busbar_plugin_loader::sign::Manifest {
        name: busbar_export_prometheus::NAME.into(),
        alias: busbar_export_prometheus::ALIAS.into(),
        kind: "export".into(),
        version: "1.6.0".into(),
        publisher: "busbar".into(),
        abi_version: busbar_contract::abi::export::ABI_VERSION,
        sha256: String::new(),
        signature: String::new(),
        description: String::new(),
        homepage: String::new(),
        license: String::new(),
        needs: Default::default(),
        settings_schema: None,
        schema_derived: false,
        host: None,
        declares: Default::default(),
        statement: None,
        former_names: Vec::new(),
    };
    let registry = PluginRegistry::empty()
        .link(vec![LinkedPlugin::door(
            manifest,
            busbar_export_prometheus::door,
        )])
        .unwrap();
    let d = Arc::new(Dispatcher::new(
        DispatchConfig::default(),
        busbar_contract::services::test_caller_binding(),
    ));
    assert!(d.lend_seal(busbar_contract::plugin::TestKernelSeal));
    let rows = ExportRows::new(&registry, d);
    let (_, problems, recorder) = rows
        .probe(
            "prometheus",
            "metrics",
            &serde_json::json!({"buffer_seconds":60}).into(),
        )
        .unwrap();
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(
        recorder,
        Some(RecorderRequirements {
            retention_seconds: 60,
            key_gauge_limit: 2000
        })
    );
    let (_, refused, _) = rows
        .probe(
            busbar_export_prometheus::ALIAS,
            "metrics",
            &serde_json::json!({"buffer_seconds":60,"bogus":1}).into(),
        )
        .expect("declared export row");
    assert_eq!(refused, [
        "export.metrics.settings: unknown field `bogus`, expected `buffer_seconds` or `key_gauge_limit`"
    ]);
    let (_, refused, _) = rows
        .probe(
            busbar_export_prometheus::ALIAS,
            "metrics",
            &serde_json::json!({"buffer_seconds":0}).into(),
        )
        .expect("declared export row");
    assert_eq!(refused.len(), 1);
    assert!(
        refused[0].starts_with("the `module: prometheus` export instance"),
        "{refused:?}"
    );
}
