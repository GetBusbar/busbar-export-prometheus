// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! **ONE SCRAPE SINK, BOTH DOORS** on the safe test host (SDK-SAFE-TEST-HOST): the prometheus
//! sink's load-time conformance (its kind, its kind ABI, its declared needs), linked and dropped
//! in, through the loader's own admit path. The crossings that need a lifecycle slot, a re-lent
//! re-call buffer or the loader's call counts stay in `conformance.rs`.

use busbar_contract::abi::export;
use busbar_contract::abi::mechanism::rendering::RENDERING_MAGIC;
use busbar_plugin_test::{
    rendering_of, ConnTable, Export, Host, Image, LoadError, Mutant, Refused, Secret,
};
use serde_json::Value;

/// The settings every opened sink is handed.
const SETTINGS: &str = r#"{"buffer_seconds":60}"#;

/// The dropped-in image's library (`busbar-export-prometheus-plugin`'s cdylib).
const LIB: &str = "busbar_export_prometheus_plugin";

#[path = "support/cdylib.rs"]
mod artifact;
use artifact::cdylib;

#[path = "support/inbound.rs"]
mod inbound;

/// The Statement a busbar build that links the sink states.
fn statement() -> Vec<u8> {
    rendering_of(busbar_export_prometheus::door).expect("the linked door renders")
}

/// A host whose connection table admits the sink's declared HTTP listener.
fn host() -> Host {
    let host = Host::new(busbar_contract::services::test_caller_binding());
    let wake = host.dispatcher().conn_waker();
    host.conns(ConnTable::Host(inbound::host(wake, None)))
}

/// The loader's refusal of an image `host.open` was handed.
fn refusal<T>(opened: Result<T, Refused>, what: &str) -> LoadError {
    match opened {
        Err(Refused::Load(err)) => err,
        Err(other) => panic!("{what}: refused after load: {other:?}"),
        Ok(_) => panic!("{what}"),
    }
}

#[test]
fn a_wrong_kind_is_refused() {
    // The linked row exactly as a busbar build states it: the real door (a mutant with no fact
    // changed) and its own Statement.
    let linked = Image::<Secret>::mutant_as(
        Mutant::of(busbar_export_prometheus::door),
        busbar_export_prometheus::door,
    );
    let err = refusal(
        host().open(linked, "metrics", SETTINGS.as_bytes()),
        "an export door is not a secret door",
    );
    assert_eq!(
        err,
        LoadError::ManifestKind {
            stated: busbar_contract::abi::mechanism::KindCode::Export,
            want: busbar_contract::abi::mechanism::KindCode::Secret,
        },
        "the linked row is rejected before its wrong-kind table is read"
    );
    let err = refusal(
        host().open(
            Image::<Secret>::cdylib(LIB, busbar_export_prometheus::door),
            "metrics",
            SETTINGS.as_bytes(),
        ),
        "the dropped-in export door is not a secret door",
    );
    assert_eq!(
        err,
        LoadError::ManifestKind {
            stated: busbar_contract::abi::mechanism::KindCode::Export,
            want: busbar_contract::abi::mechanism::KindCode::Secret,
        },
        "the dropped manifest is rejected before its wrong-kind image is loaded"
    );
}

#[test]
fn a_manifest_stating_the_1_5_5_export_abi_is_refused() {
    let mut stated = statement();
    let at = RENDERING_MAGIC.len() + 8;
    assert_eq!(
        u32::from_le_bytes(stated[at..at + 4].try_into().unwrap()),
        export::ABI_VERSION
    );
    stated[at..at + 4].copy_from_slice(&(export::ABI_VERSION - 1).to_le_bytes());
    let err = refusal(
        host().open(
            Image::<Export>::cdylib_stated(&cdylib(), &stated),
            "metrics",
            SETTINGS.as_bytes(),
        ),
        "1.5.5's export ABI is refused",
    );
    assert!(matches!(err, LoadError::ManifestKindAbi { .. }), "{err:?}");
}

#[test]
fn declared_needs_and_requested_profile_match_the_actual_plugin() {
    let rendered = busbar_contract::abi::mechanism::rendering::read(&statement())
        .expect("the actual Statement renders");
    let declares: Value =
        serde_json::from_str(busbar_export_prometheus::DECLARES).expect("declares JSON");
    let mut actual: Vec<_> = rendered
        .needs
        .iter()
        .map(|need| need.transport.as_str())
        .collect();
    actual.sort();
    actual.dedup();
    let mut declared: Vec<_> = declares["needs"]
        .as_array()
        .expect("declared transport names")
        .iter()
        .map(|name| name.as_str().expect("transport name"))
        .collect();
    declared.sort();
    declared.dedup();
    assert_eq!(actual, declared);
    assert!(
        !(cfg!(debug_assertions) && std::env::var_os("BUSBAR_EXPECT_RELEASE").is_some()),
        "BUSBAR_EXPECT_RELEASE requires --release"
    );
}
