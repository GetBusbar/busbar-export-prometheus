// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE PROMETHEUS EXPORT SINK — `export.<name>.module: prometheus`.
//!
//! A pull exporter on the MIN-3 export kind (IF §8.5): core builds the metric snapshot, hands it to
//! `render` once per scrape of a scope this sink declared (`/metrics` and `/metrics/hooks`), and serves
//! the answer on its own listener behind its own auth. The sink keeps the provided `deliver` (it
//! declares no push stream) and holds no state.

#![forbid(unsafe_code)]

mod custody;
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
mod exposition_tests;
#[cfg(test)]
mod kernel_formatter_contract;
pub mod migrate;
#[cfg(test)]
mod reference_render;
#[cfg(test)]
mod settings_tests;
mod snapshot;
#[cfg(test)]
mod snapshot_tests;
#[cfg(test)]
mod testmodel;

use std::future::Future;

use busbar_plugin_abi::export::{
    tag, ScopeRec, M_RENDER, SCOPE_HOOKS, SCOPE_METRICS, STREAM_METRICS,
};
use busbar_plugin_abi::fail::Fail;
use busbar_plugin_abi::need::ChainBytes;
use busbar_plugin_abi::plugin::{Describe, Endpoints, Open};
use busbar_plugin_abi::records::{settled, Full, Out, Writer};
use busbar_plugin_abi::types::Bytes;
use busbar_plugin_abi::{host::Host, Export};

/// The operator settings schema published in the plugin's describe (D_SCHEMA).
pub const SETTINGS_SCHEMA: &str = include_str!("../settings.schema.json");

/// The largest answer one scrape may write (core clamps it to its own ceiling).
const MAX_OUT: u64 = 16 << 20;

/// `/metrics`' content type.
const METRICS_CONTENT_TYPE: &str = "text/plain; version=0.0.4";
/// `/metrics/hooks`' content type; it carries a charset.
const HOOKS_CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

/// The well-known exposition path of the general registry.
const METRICS_PATH: &str = "/metrics";
/// The well-known exposition path of the per-hook families.
const HOOKS_PATH: &str = "/metrics/hooks";

/// One D_SCOPE body: a `ScopeRec` (`scope`, then its reserved word) and the path core mounts it at.
fn scope_body(scope: u32, path: &str) -> Vec<u8> {
    let mut body = Vec::with_capacity(std::mem::size_of::<ScopeRec>() + path.len());
    body.extend_from_slice(&scope.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    body.extend_from_slice(path.as_bytes());
    body
}

/// The prometheus sink: one opened instance. It holds no state: every scrape is core's snapshot rendered
/// afresh.
pub struct Prometheus {
    /// The canonical settings bag, when `open` converted an older shape (written back by `settled`).
    canonical: Option<Vec<u8>>,
}

impl Open for Prometheus {
    fn open(
        _h: &'static Host,
        config: ChainBytes,
    ) -> impl Future<Output = Result<Self, Fail>> + Send {
        let read = config.with(migrate::bag);
        async move {
            read.map(|read| Self {
                canonical: read.canonical,
            })
        }
    }

    fn settled(&self, w: &mut Out<'_>) -> Result<(), Full> {
        match &self.canonical {
            Some(bag) => settled::config(w, bag),
            None => Ok(()),
        }
    }

    /// Settings only: the sink opens no connection and fetches nothing, so it states no endpoint.
    fn check(_h: &Host, config: &[u8], _ends: &mut Endpoints<'_>) -> Result<(), Fail> {
        migrate::bag(config).map(|_| ())
    }

    fn describe(d: &mut Describe<'_>) {
        d.methods(M_RENDER)
            .schema(SETTINGS_SCHEMA)
            .max_out(MAX_OUT)
            .item(tag::D_STREAMS, &[STREAM_METRICS as u8])
            .item(tag::D_SCOPE, &scope_body(SCOPE_METRICS, METRICS_PATH))
            .item(tag::D_SCOPE, &scope_body(SCOPE_HOOKS, HOOKS_PATH));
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
        let content_type = if scope == SCOPE_HOOKS {
            HOOKS_CONTENT_TYPE
        } else {
            METRICS_CONTENT_TYPE
        };
        out.put_text(tag::CONTENT_TYPE, content_type)?;
        out.put(tag::BODY, body.as_bytes())?;
        Ok(())
    }
}

// The header a linked build registers and the cdylib crate exports (IF §7.7). `prometheus` is the word an
// operator wrote before the plugin had a name of its own, so it stays a former name.
busbar_plugin_abi::plugin!(Export, Prometheus, former_names: "prometheus");

// What follows is the test-side rendering over the tests' own text model (`testmodel`): the engine is run
// over families written as text, against the reference renderer, in the shapes the exposition tests need.

#[cfg(test)]
use std::borrow::Cow;

#[cfg(test)]
use custody::SecureString;
#[cfg(test)]
use exposition::Snapshot;
#[cfg(test)]
use testmodel::MetricFamily;

/// Families as the tests write them (`MetricFamily`), viewed for rendering.
#[cfg(test)]
fn view_declared(families: &[MetricFamily], names: bool) -> Snapshot<'_> {
    let samples = families.iter().map(|f| f.samples.len()).sum();
    let labels = families
        .iter()
        .flat_map(|f| &f.samples)
        .map(|s| s.labels.len())
        .sum();
    let mut snapshot = Snapshot::with_capacity(names, families.len(), samples, labels);
    for f in families {
        snapshot.family(
            Cow::Borrowed(&f.name),
            &f.kind,
            f.help.as_deref().map(Cow::Borrowed),
        );
        for s in &f.samples {
            snapshot.sample(Cow::Borrowed(&s.name));
            for (k, v) in &s.labels {
                snapshot.label(Cow::Borrowed(k), Cow::Borrowed(v));
            }
            snapshot.value(Cow::Borrowed(&s.value));
        }
    }
    snapshot
}

/// The rendering of `plan` into an owned buffer of EXACTLY its size, reserved before any private
/// label is copied: string growth never releases a prior unwiped allocation.
#[cfg(test)]
pub(crate) fn render_plan(plan: &exposition::Plan<'_, '_>) -> SecureString {
    let len = plan.len();
    let mut out = SecureString::with_capacity(len);
    plan.write(&mut out);
    debug_assert_eq!(out.len(), len);
    out
}

/// The buffer [`render_owned`] / [`render_hooks_owned`] reserve: the exact rendering size.
#[cfg(test)]
fn render_buffer(families: &[MetricFamily], blank_line: bool) -> SecureString {
    let mut snapshot = view_declared(families, blank_line);
    let plan = if blank_line {
        exposition::whole(&mut snapshot)
    } else {
        exposition::hooks(&mut snapshot)
    };
    SecureString::with_capacity(plan.len())
}

/// Render the HOOK families (`/metrics/hooks`): families by name, `# HELP` when present then `# TYPE`,
/// each family's samples in the order handed, and NO blank line between families. Every label value and
/// number is written as the host spelled it.
#[cfg(test)]
pub(crate) fn render_hooks(families: &[MetricFamily]) -> String {
    render_hooks_owned(families).into_string()
}

#[cfg(test)]
pub(crate) fn render_hooks_owned(families: &[MetricFamily]) -> SecureString {
    render_plan(&exposition::hooks(&mut view_declared(families, false)))
}

/// The Prometheus text exposition of the snapshot: `# HELP`, `# TYPE`, the samples and the
/// family-closing blank line, every label value and number exactly as the recorder wrote it, in a
/// stable order: families by kind (counter, gauge, histogram and summary, then any other) and name,
/// and each family's series by their labels.
#[cfg(test)]
pub(crate) fn render(families: &[MetricFamily]) -> String {
    render_owned(families).into_string()
}

#[cfg(test)]
pub(crate) fn render_owned(families: &[MetricFamily]) -> SecureString {
    render_plan(&exposition::whole(&mut view_declared(families, true)))
}

/// The reference renderer's family writer, for tests that render in a supplied order.
#[cfg(test)]
use reference_render::write_family;

#[cfg(test)]
#[path = "tests/lib_tests.rs"]
mod tests;
