// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Stateless pull-based Prometheus export plugin (`prometheus`).
//! Renders host metric snapshots for `/metrics` and `/metrics/hooks` on each scrape.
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

/// Published JSON Schema for operator settings.
pub const SETTINGS_SCHEMA: &str = include_str!("../settings.schema.json");

const MAX_OUT: usize = 16 << 20;
const RECORD_HEAD: usize = 8;

const METRICS_CONTENT_TYPE: &str = "text/plain; version=0.0.4";
const HOOKS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

const METRICS_PATH: &str = "/metrics";
const HOOKS_PATH: &str = "/metrics/hooks";

/// Recorder defaults declared via `D_RECORDER`: retention is 0 because `buffer_seconds` is
/// required in settings; `key_gauge_limit` matches the schema default.
const RECORDER_RETENTION_S: u64 = 0;
const RECORDER_KEY_GAUGE_LIMIT: u64 = 2000;

/// Stateless Prometheus scrape export plugin.
pub struct Prometheus;

impl Plugin for Prometheus {
    const SCHEMA: &'static str = SETTINGS_SCHEMA;

    fn open(_cx: Ctx<'static>, settings: &[u8]) -> Result<Self, Fail> {
        settings::check(settings).map(|()| Self)
    }

    fn describe(d: &mut Describe<'_>) {
        d.max_out(MAX_OUT as u64)
            .streams(&[Stream::METRICS])
            .recorder(RECORDER_RETENTION_S, RECORDER_KEY_GAUGE_LIMIT)
            .scope(Scope::METRICS, METRICS_PATH)
            .scope(Scope::HOOKS, HOOKS_PATH);
    }
}

impl Export for Prometheus {
    const RENDERS: bool = true;

    fn render(
        &self,
        _cx: Ctx<'_>,
        scope: Scope,
        snapshot: Snapshot<'_>,
        out: &mut Body<'_, '_>,
    ) -> Result<(), Fail> {
        let body = snapshot::render(scope, snapshot)?;
        // The host may cap this answer below `MAX_OUT`; `Full` alone carries no words.
        out.content_type(content_type(scope))
            .map_err(|_| exposition::too_large())?;
        out.body(body.as_slice())
            .map_err(|_| exposition::too_large())
    }
}

fn content_type(scope: Scope) -> &'static str {
    if scope == Scope::HOOKS {
        HOOKS_CONTENT_TYPE
    } else {
        METRICS_CONTENT_TYPE
    }
}

/// Maximum body length fitting inside `MAX_OUT` after the padded `CONTENT_TYPE` and `BODY` headers.
fn body_limit(scope: Scope) -> usize {
    MAX_OUT - RECORD_HEAD - content_type(scope).len().next_multiple_of(8) - RECORD_HEAD
}

busbar_plugin_sdk::typed_plugin!(Export, Prometheus, former_names: "prometheus");
