// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE PROMETHEUS EXPORT SINK — `export.<name>.module: prometheus`.
//!
//! A pull exporter on the MIN-3 export kind (IF §8.5): core builds the metric snapshot, hands it to
//! `render` once per scrape of a scope this sink declared (`/metrics` and `/metrics/hooks`), and serves
//! the answer on its own listener behind its own auth. The sink keeps the provided `deliver` (it
//! declares no push stream) and holds no state.

#![forbid(unsafe_code)]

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
mod snapshot_tests;
#[cfg(test)]
mod testmodel;

use std::future::Future;

use busbar_plugin_abi::export::{tag, M_RENDER, SCOPE_HOOKS, SCOPE_METRICS, STREAM_METRICS};
use busbar_plugin_abi::fail::Fail;
use busbar_plugin_abi::need::ChainBytes;
use busbar_plugin_abi::plugin::{Describe, Endpoints, Open};
use busbar_plugin_abi::records::{Out, Writer};
use busbar_plugin_abi::types::Bytes;
use busbar_plugin_abi::{host::Host, Export};

/// The operator settings schema published in the plugin's describe (D_SCHEMA).
pub const SETTINGS_SCHEMA: &str = include_str!("../settings.schema.json");

/// The largest answer one scrape may write (core clamps it to its own ceiling).
const MAX_OUT: usize = 16 << 20;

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

impl Open for Prometheus {
    fn open(
        _h: &'static Host,
        config: ChainBytes,
    ) -> impl Future<Output = Result<Self, Fail>> + Send {
        std::future::ready(config.with(settings::check).map(|()| Self))
    }

    /// Settings only: the sink opens no connection and fetches nothing, so it states no endpoint.
    fn check(_h: &Host, config: &[u8], _ends: &mut Endpoints<'_>) -> Result<(), Fail> {
        settings::check(config)
    }

    fn describe(d: &mut Describe<'_>) {
        d.methods(M_RENDER)
            .schema(SETTINGS_SCHEMA)
            .max_out(MAX_OUT as u64)
            .item(tag::D_STREAMS, &[STREAM_METRICS as u8])
            .item_parts(
                tag::D_RECORDER,
                &[
                    &RECORDER_RETENTION_S.to_le_bytes(),
                    &RECORDER_KEY_GAUGE_LIMIT.to_le_bytes(),
                ],
            );
        // One D_SCOPE each: a `ScopeRec` (the scope, then its reserved word) and the path core mounts it at.
        for (scope, path) in [(SCOPE_METRICS, METRICS_PATH), (SCOPE_HOOKS, HOOKS_PATH)] {
            d.item_parts(
                tag::D_SCOPE,
                &[&scope.to_le_bytes(), &[0; 4], path.as_bytes()],
            );
        }
    }
}

impl Export for Prometheus {
    /// The snapshot core lent, rendered as the exposition of `scope`: CONTENT_TYPE, then BODY.
    fn render(
        &self,
        _h: &Host,
        scope: u32,
        snapshot: Bytes<'_>,
        out: &mut Out<'_>,
    ) -> Result<(), Fail> {
        let body = snapshot::render(scope, snapshot.get())?;
        out.put_text(tag::CONTENT_TYPE, content_type(scope))?;
        out.put(tag::BODY, body.as_slice())?;
        Ok(())
    }
}

/// The content type of `scope`'s answer: `/metrics/hooks` carries a charset, `/metrics` does not.
const fn content_type(scope: u32) -> &'static str {
    if scope == SCOPE_HOOKS {
        HOOKS_CONTENT_TYPE
    } else {
        METRICS_CONTENT_TYPE
    }
}

// The header a linked build registers and the cdylib crate exports (IF §7.7). `prometheus` is the word an
// operator wrote before the plugin had a name of its own, so it stays a former name.
busbar_plugin_abi::plugin!(Export, Prometheus, former_names: "prometheus");
