// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE SETTINGS: `open` (and `check`, which opens) read the operator's bag through [`check`], so one reading
//! serves the boot, a reload and an admin install.
//!
//! Every bag this sink ever accepted is the current one (`buffer_seconds`, `key_gauge_limit`), so
//! there is no older shape to convert (IF §47) and `open` writes nothing back. An unknown or missing
//! setting is refused naming the setting; a wrongly typed value is refused naming its type without
//! echoing the value. The sink only validates these settings and annotates them with
//! `x-busbar-recorder` in the schema; Busbar 1.6.0 core currently uses a fixed 300-second retention
//! window and does not yet emit per-key gauges.

use busbar_plugin_sdk::typed::{refused::R_CONFIG, Fail};
use serde::de::IgnoredAny;

/// The `settings:` an operator writes for this sink, field for field the configuration grammar's shape.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Bag {
    /// REQUIRED: retention window in seconds (positive). Validated here; Busbar 1.6.0 core
    /// currently uses a fixed 300-second retention window.
    buffer_seconds: u64,
    /// Per-key scrape-time projection bound, validated only (0 here when omitted; schema default
    /// is 2000). Busbar 1.6.0 core does not yet emit per-key gauges.
    #[serde(default, rename = "key_gauge_limit")]
    _key_gauge_limit: u64,
}

/// The zero-retention refusal. Turning metrics off takes both steps: core opens every configured
/// instance whatever `telemetry.enabled` says, and without one its built-in encoder serves `/metrics`.
const ZERO_RETENTION: &str =
    "the `module: prometheus` export instance sets settings.buffer_seconds: 0, \
     which retains no observations — every scrape would report empty quantiles while still paying \
     the recording cost. Name a positive retention window in seconds, or remove this instance and \
     set telemetry.enabled: false to disable /metrics";

/// The refusal of a bag that is JSON but not an object.
const NOT_AN_OBJECT: &str = "settings: the settings bag is not a JSON object";

/// Maximum length in bytes of the sanitized serde message in a one-line `R_CONFIG` refusal.
const MAX_ERROR_LEN: usize = 256;

/// Escapes ASCII/Unicode control characters (including `\n`, `\r`, `\t`) and bounds the length so
/// an attacker- or operator-controlled unknown field name cannot inject log lines or bloat replies.
fn sanitize(text: &str) -> String {
    const ELLIPSIS: &str = "...";
    let mut out = String::with_capacity(text.len().min(MAX_ERROR_LEN));
    for c in text.chars() {
        if c.is_control() {
            for esc in c.escape_default() {
                if out.len() + esc.len_utf8() > MAX_ERROR_LEN {
                    while out.len() + ELLIPSIS.len() > MAX_ERROR_LEN {
                        out.pop();
                    }
                    out.push_str(ELLIPSIS);
                    return out;
                }
                out.push(esc);
            }
        } else {
            if out.len() + c.len_utf8() > MAX_ERROR_LEN {
                while out.len() + ELLIPSIS.len() > MAX_ERROR_LEN {
                    out.pop();
                }
                out.push_str(ELLIPSIS);
                return out;
            }
            out.push(c);
        }
    }
    out
}

/// Cuts the value serde quotes out of an `invalid type` or `invalid value` message, keeping its type:
/// the value may be a secret typed into the wrong setting.
fn drop_value(text: &mut String) {
    if !text.starts_with("invalid type: ") && !text.starts_with("invalid value: ") {
        return;
    }
    if let (Some(value), Some(expected)) = (text.find(['"', '`']), text.rfind(", expected ")) {
        if value < expected {
            let kind = text[..value].trim_end().len();
            text.replace_range(kind..expected, "");
        }
    }
}

/// serde's words for `e`, without the ` at line L column C` and input fragment sonic-rs appends: the
/// refusal is one line the host prefixes with the instance, the position in a bag the operator never
/// typed as one document says nothing, and the fragment, like a quoted value, would echo the bag.
fn words(e: &sonic_rs::Error) -> String {
    let mut text = e.to_string();
    if e.line() != 0 {
        let position = format!(" at line {} column {}", e.line(), e.column());
        let end = text.match_indices(&position).map(|(at, _)| at).find(|&at| {
            let rest = &text[at + position.len()..];
            rest.is_empty() || rest.starts_with("\n\n\t")
        });
        if let Some(end) = end {
            text.truncate(end);
        }
    }
    drop_value(&mut text);
    sanitize(&text)
}

/// Reads `bytes`, the settings bag.
///
/// # Errors
/// REFUSED `R_CONFIG`, one line: `settings: <serde's words>` for a malformed bag, [`NOT_AN_OBJECT`]
/// for JSON of another shape, [`ZERO_RETENTION`] for a window that retains nothing.
pub(crate) fn check(bytes: &[u8]) -> Result<(), Fail> {
    let unread =
        |e: sonic_rs::Error| Fail::refused_because(R_CONFIG, format!("settings: {}", words(&e)));
    // serde would read `Bag` from an array too, and name the private struct in refusing the rest.
    if bytes.trim_ascii_start().first() != Some(&b'{') {
        sonic_rs::from_slice::<IgnoredAny>(bytes).map_err(unread)?;
        return Err(Fail::refused_because(R_CONFIG, NOT_AN_OBJECT));
    }
    let bag: Bag = sonic_rs::from_slice(bytes).map_err(unread)?;
    if bag.buffer_seconds == 0 {
        return Err(Fail::refused_because(R_CONFIG, ZERO_RETENTION));
    }
    Ok(())
}
