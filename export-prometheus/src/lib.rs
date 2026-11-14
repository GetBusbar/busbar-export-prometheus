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
#[cfg(test)]
mod recording_tests;
#[cfg(test)]
mod snapshot_reader;
#[cfg(test)]
mod snapshot_reader_tests;

use busbar_contract::abi::sdk::export::second_instances;
use busbar_contract::abi::sdk::life::settings_as;
#[cfg(test)]
use busbar_contract::abi::sdk::MetricFamily;
use encoding::{FamilySrc, Mode, SampleSrc, Text};
use std::fmt::Write as _;
use zeroize::Zeroizing;

/// Reserve the complete rendering before copying any private label. String growth must never
/// release a prior unwiped allocation. All additions are checked before an output owner exists.
fn render_buffer<F: FamilySrc>(families: &[F], mode: Mode, blank_line: bool) -> Zeroizing<String> {
    let mut bytes = 0usize;
    let mut add = |n: usize| {
        bytes = bytes
            .checked_add(n)
            .expect("metric rendering size overflow")
    };
    for f in families {
        let name = mode.name_len(f.name());
        add(9);
        add(name);
        add(f.kind().len());
        if let Some(help) = f.help() {
            add(9);
            add(name);
            add(mode.text_len(help, false));
        }
        for s in f.samples() {
            add(mode.name_len(s.name()));
            add(2);
            add(s.value().len());
            if s.label_count() != 0 {
                add(2);
                add(s.label_count() - 1);
                for (k, v) in s.labels() {
                    add(mode.name_len(k));
                    add(mode.text_len(v, true));
                    add(3);
                }
            }
        }
        if blank_line {
            add(1);
        }
    }
    Zeroizing::new(String::with_capacity(bytes))
}

/// One family in the Prometheus TEXT exposition format: `# HELP` (when present), `# TYPE`, the
/// `samples` as handed, and a blank line when `blank_line` (the host exposition closes each family
/// with one; the hook exposition does not). Every label value and number is written as the snapshot
/// carries it, normalized as `mode` says.
fn write_family<'a, F: FamilySrc>(
    out: &mut String,
    f: &F,
    samples: impl Iterator<Item = &'a F::Sample>,
    blank_line: bool,
    mode: Mode,
) where
    F::Sample: 'a,
{
    let name = mode.name(f.name(), true);
    if let Some(help) = f.help() {
        let _ = writeln!(out, "# HELP {name} {}", mode.text(help, false));
    }
    let _ = writeln!(out, "# TYPE {name} {}", f.kind());
    for s in samples {
        out.push_str(&mode.name(s.name(), true));
        if s.label_count() != 0 {
            out.push('{');
            for (i, (k, v)) in s.labels().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let _ = write!(out, "{}=\"{}\"", mode.name(k, false), mode.text(v, true));
            }
            out.push('}');
        }
        let _ = writeln!(out, " {}", s.value());
    }
    if blank_line {
        out.push('\n');
    }
}

/// Render the host's HOOK families (`/metrics/hooks`, the export kind's `scrape` with
/// `SCRAPE_FLAG_HOOK_FAMILIES`): families by name, `# HELP` when present then `# TYPE`, each
/// family's samples in the order handed, and NO blank line between families. Every label value and
/// number is written as the host spelled it.
#[cfg(test)]
pub(crate) fn render_hooks<F: FamilySrc>(families: &[F]) -> String {
    let mut out = render_hooks_owned(families);
    std::mem::take(&mut *out)
}

pub(crate) fn render_hooks_owned<F: FamilySrc>(families: &[F]) -> Zeroizing<String> {
    let mode = Mode::HOOKS;
    let mut ordered: Vec<&F> = families.iter().collect();
    ordered.sort_by(|a, b| mode.name_cmp(a.name(), b.name()));
    let mut out = render_buffer(families, mode, false);
    for f in ordered {
        write_family(&mut out, f, f.samples().iter(), false, mode);
    }
    out
}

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

/// The Prometheus text exposition of the snapshot: `# HELP`, `# TYPE`, the samples and the
/// family-closing blank line, every label value and number exactly as the recorder wrote it, in a
/// stable order: families by kind (counter, gauge, histogram and summary, then any other) and name,
/// and each family's series by their labels.
#[cfg(test)]
pub(crate) fn render<F: FamilySrc>(families: &[F]) -> String {
    let mut out = render_owned(families);
    std::mem::take(&mut *out)
}

pub(crate) fn render_owned<F: FamilySrc>(families: &[F]) -> Zeroizing<String> {
    let mode = Mode::HOST;
    let mut out = render_buffer(families, mode, true);
    let ordered = canonical_order(families, mode);
    let mut start = 0;
    while start < ordered.len() {
        let first = ordered[start];
        let mut end = start + 1;
        while end < ordered.len()
            && mode.name_cmp(ordered[end].name(), first.name()).is_eq()
            && ordered[end].kind() == first.kind()
        {
            end += 1;
        }
        // Normalization can give distinct raw names the same wire name. Keep
        // every sample and emit the family header once, as the recorder did
        // before normalization moved into this exporter.
        let group = &ordered[start..end];
        let header = group
            .iter()
            .copied()
            .find(|f| f.help().is_some())
            .unwrap_or(first);
        let samples = group.iter().flat_map(|family| family.samples());
        write_family(
            &mut out,
            header,
            ordered_series(first.kind(), samples, mode),
            true,
            mode,
        );
        start = end;
    }
    out
}

/// A family kind's place in the stable order: counters, then gauges, then distributions
/// (histogram and summary), then anything else.
fn kind_rank(kind: &str) -> u8 {
    match kind {
        "counter" => 0,
        "gauge" => 1,
        "histogram" | "summary" => 2,
        _ => 3,
    }
}

/// The snapshot in a STABLE order: families grouped by KIND — every counter, then every gauge,
/// then every histogram/summary (a distribution) — and by name within a kind's group.
fn canonical_order<F: FamilySrc>(families: &[F], mode: Mode) -> Vec<&F> {
    let mut out: Vec<&F> = families.iter().collect();
    out.sort_by(|a, b| {
        kind_rank(a.kind())
            .cmp(&kind_rank(b.kind()))
            .then_with(|| mode.name_cmp(a.name(), b.name()))
            .then_with(|| a.kind().cmp(b.kind()))
    });
    out
}

/// Samples from one wire family in stable series order, preserving duplicates.
fn ordered_series<'a, S: SampleSrc + 'a>(
    kind: &str,
    samples: impl Iterator<Item = &'a S>,
    mode: Mode,
) -> impl Iterator<Item = &'a S> {
    let mut series: std::collections::BTreeMap<Vec<(Text<'a>, Text<'a>)>, Vec<&'a S>> =
        std::collections::BTreeMap::new();
    // Only the kind that owns a label sets it aside: other kinds (and a user's own `quantile` on a
    // histogram, `le` on a summary) key on the full label set.
    let aside = match kind {
        "histogram" => Some("le"),
        "summary" => Some("quantile"),
        _ => None,
    };
    for sample in samples {
        let key = sample
            .labels()
            .map(|(k, v)| (mode.name(k, false), mode.text(v, true)))
            .filter(|(k, _)| Some(&**k) != aside)
            .collect();
        series.entry(key).or_default().push(sample);
    }
    series.into_values().flatten()
}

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
