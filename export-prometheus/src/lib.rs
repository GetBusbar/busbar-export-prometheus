// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE PROMETHEUS EXPORT SINK — `export.<name>.module: prometheus`.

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
pub(crate) mod door;
// The door's cold code (refusal words, check findings), outside the marker.
mod cold;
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
mod custody;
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
pub(crate) mod exposition;
#[cfg(test)]
mod exposition_tests;
#[cfg(test)]
mod recording_tests;
#[cfg(test)]
mod reference_render;
#[cfg(test)]
mod snapshot_reader;
#[cfg(test)]
mod snapshot_reader_tests;

use busbar_contract::abi::sdk::export::second_instances;
use busbar_contract::abi::sdk::life::settings_as;
#[cfg(test)]
use busbar_contract::abi::sdk::MetricFamily;
use busbar_contract::secure::SecureString;
use exposition::Snapshot;
use std::borrow::Cow;

/// The limits check across every configured instance, in configuration order: the sink states the
/// `one_instance` mark, so each extra instance is refused, naming the first.
pub(crate) fn check_limits(instances: &[String]) -> Vec<String> {
    second_instances(
        instances,
        ALIAS,
        "Prometheus serves the ONE well-known /metrics route, so a second instance could \
         only be silently ignored — keep a single instance.",
    )
}

/// The plugin's canonical name.
pub const NAME: &str = "busbar-export-prometheus";

/// The `module:` an operator writes, the alias on either door.
pub const ALIAS: &str = "prometheus";

/// What this sink DECLARES to the host (the manifest's `declares` section, `declares.json`, which
/// `busbar-plugin-pack --declares-file` signs into the tarball).
pub const DECLARES: &str = include_str!("../declares.json");

/// The operator settings schema published in the plugin's signed Statement.
pub(crate) const SETTINGS_SCHEMA: &str = include_str!("../settings.schema.json");

/// The `settings:` an operator writes for this sink, field for field the configuration grammar's
/// shape. This plugin maps them to neutral host recorder requirements at validated OPEN.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct PrometheusSettings {
    /// REQUIRED: the retention window of the rolling quantile summary, in seconds — positive.
    buffer_seconds: u64,
    /// The per-key scrape-time projection bound, 2000 when omitted.
    #[serde(default = "default_key_gauge_limit")]
    key_gauge_limit: usize,
}

fn default_key_gauge_limit() -> usize {
    2000
}

/// The zero-retention refusal, word for word as the configuration has always reported it.
const ZERO_RETENTION: &str =
    "the `module: prometheus` export instance sets settings.buffer_seconds: 0, \
     which retains no observations — every scrape would report empty quantiles while still paying \
     the recording cost. Name a positive retention window in seconds, or remove the instance to \
     turn metrics off";

/// The settings refusal, as one complete line: a malformed bag is `settings: <serde's words>`; a
/// zero retention window is refused rather than served inert (omitting the instance is how
/// collection is turned off).
///
/// # Errors
/// The line, when the settings are refused.
pub(crate) fn validate(settings: &[u8]) -> Result<(), String> {
    recorder_requirements(settings).map(|_| ())
}

pub(crate) fn recorder_requirements(
    settings: &[u8],
) -> Result<busbar_contract::export_calls::RecorderRequirements, String> {
    let parsed: PrometheusSettings = settings_as(settings).map_err(|r| {
        r.text()
            .map(std::string::ToString::to_string)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "settings did not parse".to_string())
    })?;
    if parsed.buffer_seconds == 0 {
        return Err(ZERO_RETENTION.to_string());
    }
    Ok(busbar_contract::export_calls::RecorderRequirements {
        retention_seconds: parsed.buffer_seconds,
        key_gauge_limit: parsed.key_gauge_limit,
    })
}

/// The SDK's decoded snapshot families, viewed for rendering: every text borrowed, except one
/// that normalization (`names`, the host exposition) or escaping changes.
pub(crate) fn view(
    families: &[busbar_contract::export_calls::Family],
    names: bool,
) -> Snapshot<'_> {
    let samples = families.iter().map(|f| f.samples.len()).sum();
    let labels = families
        .iter()
        .flat_map(|f| &f.samples)
        .map(|s| s.labels.len())
        .sum();
    let mut snapshot = Snapshot::with_capacity(names, families.len(), samples, labels);
    for f in families {
        let kind = busbar_contract::export_calls::type_word(f.kind).unwrap_or("untyped");
        snapshot.family(
            Cow::Borrowed(&f.name),
            kind,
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

/// Families as the SDK declares them (`MetricFamily`), viewed for rendering.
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
    render_exact(plan, plan.len())
}

/// [`render_plan`] with the size already counted (`len == plan.len()`).
pub(crate) fn render_exact(plan: &exposition::Plan<'_, '_>, len: usize) -> SecureString {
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

/// Render the host's HOOK families (`/metrics/hooks`, the export kind's `scrape` with
/// `SCRAPE_FLAG_HOOK_FAMILIES`): families by name, `# HELP` when present then `# TYPE`, each
/// family's samples in the order handed, and NO blank line between families. Every label value and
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

/// The validated entry and generated registration descriptor.
pub use door::{door, MACRO_DOOR};

#[cfg(test)]
mod kernel_formatter_contract;

// Source-only composition fixtures are expanded only by the root test harness.

#[cfg(test)]
#[path = "loader_ownership_tests.rs"]
mod loader_ownership_tests;
