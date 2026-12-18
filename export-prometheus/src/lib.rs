// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE PROMETHEUS EXPORT SINK — `export.<name>.module: prometheus`.
//!
//! A pull exporter on the typed export trait (IF §8.5): core builds the metric snapshot, hands it to
//! `render` once per scrape of a scope this sink declared (`/metrics` and `/metrics/hooks`), and serves
//! the answer on its own listener behind its own auth. The sink keeps the provided `deliver` (it
//! declares no push stream) and holds no state.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

// busbar:request-path
#[cfg_attr(
    not(test),
    deny(
        clippy::disallowed_macros,
        clippy::disallowed_methods,
        clippy::disallowed_types,
        clippy::redundant_clone,
        clippy::format_push_string,
        clippy::needless_collect,
        clippy::or_fun_call,
        clippy::needless_pass_by_value,
        clippy::allow_attributes,
        clippy::allow_attributes_without_reason
    )
)]
mod encoding;
#[cfg(test)]
mod encoding_tests;
// busbar:request-path
#[cfg_attr(
    not(test),
    deny(
        clippy::disallowed_macros,
        clippy::disallowed_methods,
        clippy::disallowed_types,
        clippy::redundant_clone,
        clippy::format_push_string,
        clippy::needless_collect,
        clippy::or_fun_call,
        clippy::needless_pass_by_value,
        clippy::allow_attributes,
        clippy::allow_attributes_without_reason
    )
)]
mod exposition;
#[cfg(test)]
mod reference_render;
#[cfg(test)]
mod scrape_tests;
mod settings;
#[cfg(test)]
mod settings_tests;
#[cfg(test)]
mod snapshot_tests;
// busbar:request-path
#[cfg_attr(
    not(test),
    deny(
        clippy::disallowed_macros,
        clippy::disallowed_methods,
        clippy::disallowed_types,
        clippy::redundant_clone,
        clippy::format_push_string,
        clippy::needless_collect,
        clippy::or_fun_call,
        clippy::needless_pass_by_value,
        clippy::allow_attributes,
        clippy::allow_attributes_without_reason
    )
)]
mod snapshot;
#[cfg(test)]
#[path = "testmodel_tests.rs"]
mod testmodel;

use busbar_plugin_sdk::typed::export::{Body, Export, ExportDescribe, Scope, Snapshot, Stream};
use busbar_plugin_sdk::typed::{Ctx, Describe, Fail, Plugin};

/// The operator settings schema published in the plugin's describe (D_SCHEMA).
pub const SETTINGS_SCHEMA: &str = include_str!("../settings.schema.json");

/// The largest answer one scrape may write (core clamps it to its own ceiling).
const MAX_OUT: usize = 16 << 20;
/// The head of each answer record (the content type, then the body); a record pads to 8 bytes.
const RECORD_HEAD: usize = 8;

/// `/metrics`' content type.
const METRICS_CONTENT_TYPE: &str = "text/plain; version=0.0.4";
/// `/metrics/hooks`' content type; it carries a charset.
const HOOKS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// The well-known exposition path of the general registry.
const METRICS_PATH: &str = "/metrics";
/// The well-known exposition path of the per-hook families.
const HOOKS_PATH: &str = "/metrics/hooks";

/// The D_RECORDER declaration (a `RecorderRec`: `retention_s`, then `key_gauge_limit`): this sink
/// is the consumer of the host recorder that backs `/metrics`. Neither field is a number of its
/// own: the settings schema marks `buffer_seconds` and `key_gauge_limit` (`x-busbar-recorder`), so
/// the host takes each from the instance's settings. The retention is declared 0 because
/// `buffer_seconds` is required (an instance without it is refused); the per-key bound is the
/// published schema's default, kept when `key_gauge_limit` is left out.
const RECORDER_RETENTION_S: u64 = 0;
/// `key_gauge_limit`'s default in the published settings schema.
const RECORDER_KEY_GAUGE_LIMIT: u64 = 2000;

/// The prometheus sink: one opened instance. It holds no state: every scrape is core's snapshot rendered
/// afresh.
pub struct Prometheus;

impl Plugin for Prometheus {
    const SCHEMA: &'static str = SETTINGS_SCHEMA;

    /// Settings only (`check` opens them too): the sink opens no connection and fetches nothing, so it states no
    /// endpoint.
    fn open(_cx: Ctx<'static>, settings: &[u8]) -> Result<Self, Fail> {
        settings::check(settings).map(|()| Self)
    }

    fn describe(d: &mut Describe<'_>) {
        // One scope each: the path core mounts it at.
        d.max_out(MAX_OUT as u64)
            .streams(&[Stream::METRICS])
            .recorder(RECORDER_RETENTION_S, RECORDER_KEY_GAUGE_LIMIT)
            .scope(Scope::METRICS, METRICS_PATH)
            .scope(Scope::HOOKS, HOOKS_PATH);
    }
}

impl Export for Prometheus {
    const RENDERS: bool = true;

    /// The snapshot core lent, rendered as the exposition of `scope`: CONTENT_TYPE, then BODY.
    fn render(
        &self,
        _cx: Ctx<'_>,
        scope: Scope,
        snapshot: Snapshot<'_>,
        out: &mut Body<'_, '_>,
    ) -> Result<(), Fail> {
        let body = snapshot::render(scope, snapshot)?;
        out.content_type(content_type(scope))?;
        out.body(body.as_slice())?;
        Ok(())
    }
}

/// The content type of `scope`'s answer: `/metrics/hooks` carries a charset, `/metrics` does not.
fn content_type(scope: Scope) -> &'static str {
    if scope == Scope::HOOKS {
        HOOKS_CONTENT_TYPE
    } else {
        METRICS_CONTENT_TYPE
    }
}

/// The largest body `scope`'s answer holds: `MAX_OUT` less the content type record and the body's
/// own record head, so a body within it always fits the answer.
fn body_limit(scope: Scope) -> usize {
    MAX_OUT - RECORD_HEAD - content_type(scope).len().next_multiple_of(8) - RECORD_HEAD
}

// The header a linked build registers and the cdylib crate exports (IF §7.7). `prometheus` is the word an
// operator wrote before the plugin had a name of its own, so it stays a former name.
busbar_plugin_sdk::typed_plugin!(Export, Prometheus, former_names: "prometheus");
