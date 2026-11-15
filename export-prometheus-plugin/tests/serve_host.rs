// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! **THE SINK'S OWN ROUTES, BOTH DOORS**, on the safe test host (SDK-SAFE-TEST-HOST): the
//! Statement declares the listener need behind the data binding, and the loader's typed export
//! instance serves `/metrics` and `/metrics/hooks` from the host snapshot service
//! (`snapshot.read`), LINKED and DROPPED IN. The raw ticketed `serve` transcripts stay in
//! `serve.rs`.

#[path = "../../export-prometheus/src/snapshot_reader.rs"]
mod snapshot_reader;
use snapshot_reader::parse_families;

use std::sync::{Arc, Mutex};

use busbar_contract::abi::host::service::{SNAPSHOT_SCOPE_HOOKS, SNAPSHOT_SCOPE_WHOLE};
use busbar_contract::export_calls::{ExportCalls, Family, ServeRequest};
use busbar_contract::services::Snapshot;
use busbar_plugin_test::{both, rendering_of, ConnTable, Export, Host, Ran, Reading, Services};

/// The recorder's exposition the whole snapshot holds.
const OWN: &str = "# TYPE busbar_requests_total counter\n\
                   busbar_requests_total{pool=\"a\\\"b\",outcome=\"ok\"} 3\n\
                   \n\
                   # HELP busbar_request_duration_seconds request latency\n\
                   # TYPE busbar_request_duration_seconds histogram\n\
                   busbar_request_duration_seconds_bucket{le=\"+Inf\"} 2\n\
                   busbar_request_duration_seconds_sum 0.75\n\
                   busbar_request_duration_seconds_count 2\n\
                   \n";

/// The hook families: one hook's counter, as the host folds it.
const HOOKS: &str = "# HELP rr_hits hits\n# TYPE rr_hits counter\nrr_hits{hook=\"rr\"} 4\n\n";

/// The dropped-in image's library (`busbar-export-prometheus-plugin`'s cdylib).
const LIB: &str = "busbar_export_prometheus_plugin";

#[path = "support/inbound.rs"]
mod inbound;

fn families(text: &str) -> Vec<Family> {
    parse_families(text).expect("an exposition")
}

/// The host's scripted snapshot (the scope picks the whole or the hook families): not ready
/// until `ready` is set, and every scope it was read for.
#[derive(Default)]
struct Snapshots {
    ready: Mutex<bool>,
    scopes: Mutex<Vec<u32>>,
}

impl Snapshots {
    fn read(&self, scope: u32) -> Snapshot {
        self.scopes.lock().unwrap().push(scope);
        if !*self.ready.lock().unwrap() {
            return Snapshot::NotReady;
        }
        Snapshot::Families(families(if scope == 0 { OWN } else { HOOKS }))
    }
}

/// A host serving `snapshots` (and a clock at zero) whose connection table admits the sink's
/// declared HTTP listener.
fn host(snapshots: &Arc<Snapshots>) -> Host {
    let served = Arc::clone(snapshots);
    let services = Services::new()
        .on_now(|| Reading {
            wall_ns: 0,
            mono_ns: 0,
        })
        .on_snapshot_read(move |_, scope, _| Ran::Now(served.read(scope).stored()));
    let host =
        Host::new(busbar_contract::services::test_caller_binding()).services(Arc::new(services));
    let wake = host.dispatcher().conn_waker();
    host.conns(ConnTable::Host(inbound::host(wake, None)))
}

#[test]
fn the_listener_need_names_the_existing_data_binding() {
    let statement = rendering_of(busbar_export_prometheus::door).expect("the linked door renders");
    let rendered =
        busbar_contract::abi::mechanism::rendering::read(&statement).expect("the Statement reads");
    assert_eq!(rendered.needs.len(), 1);
    let need = &rendered.needs[0];
    assert_eq!(
        need.direction,
        busbar_contract::abi::host::conn::connector::DIRECTION_INBOUND
    );
    assert_eq!(need.transport, "http");
    assert_eq!(need.target_from, "listen");
    assert!(need.auth.is_empty());
}

#[test]
fn the_host_calls_keep_the_declared_route_policy_and_serve_both_scopes() {
    both::<Export>(LIB, busbar_export_prometheus::door, |image, img| {
        let snapshots = Arc::new(Snapshots::default());
        let instance = host(&snapshots)
            .export(img, "export.metrics", br#"{"buffer_seconds":60}"#)
            .expect("the export instance opens");
        assert_eq!(instance.public_routes(), ["/metrics", "/metrics/hooks"]);
        assert_eq!(instance.persistent_routes(), ["/metrics/hooks"]);
        for (path, content_type, body) in [
            ("/metrics", "text/plain; version=0.0.4", OWN),
            (
                "/metrics/hooks",
                "text/plain; version=0.0.4; charset=utf-8",
                "# HELP rr_hits hits\n# TYPE rr_hits counter\nrr_hits{hook=\"rr\"} 4\n",
            ),
        ] {
            let request = ServeRequest {
                method: "GET",
                path,
                query: None,
                headers: &[],
                body: &[],
            };
            *snapshots.ready.lock().unwrap() = false;
            let not_ready = instance.serve(&request).expect("the boot answer");
            assert_eq!(not_ready.status, 503, "{image}, {path}");
            assert_eq!(
                not_ready.headers,
                [(String::from("retry-after"), String::from("1"))]
            );
            assert!(not_ready.body.is_empty());
            *snapshots.ready.lock().unwrap() = true;
            let ready = instance.serve(&request).expect("the recorder answer");
            assert_eq!(ready.status, 200, "{image}, {path}");
            assert_eq!(
                ready.headers,
                [(String::from("content-type"), content_type.to_string())]
            );
            assert_eq!(ready.body, body.as_bytes(), "{image}, {path}");
        }
        assert_eq!(
            *snapshots.scopes.lock().unwrap(),
            [
                SNAPSHOT_SCOPE_WHOLE,
                SNAPSHOT_SCOPE_WHOLE,
                SNAPSHOT_SCOPE_HOOKS,
                SNAPSHOT_SCOPE_HOOKS,
            ]
        );
    });
}
