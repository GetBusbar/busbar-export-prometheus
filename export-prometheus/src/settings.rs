// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE SETTINGS: `open` (and `check`, which opens) read the operator's bag through [`check`], so one reading
//! serves the boot, a reload and an admin install.
//!
//! Every bag this sink ever accepted is the current one (`buffer_seconds`, `key_gauge_limit`), so
//! there is no older shape to convert (IF §47) and `open` writes nothing back. A bag this sink cannot
//! read, an unknown setting included, is refused naming the setting. The sink only validates them:
//! the recorder they describe is the host's, which takes both from the instance's settings through
//! the schema's `x-busbar-recorder` marks.

use busbar_plugin_sdk::typed::{refused::R_CONFIG, Fail};

/// The `settings:` an operator writes for this sink, field for field the configuration grammar's shape.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Bag {
    /// REQUIRED: the retention window of the rolling quantile summary, in seconds — positive.
    buffer_seconds: u64,
    /// The per-key scrape-time projection bound, validated only (0 here when omitted; the host
    /// applies the published schema default, 2000).
    #[serde(default, rename = "key_gauge_limit")]
    _key_gauge_limit: u64,
}

/// The zero-retention refusal, pointing operators at `telemetry.enabled: false` (removing the
/// instance alone leaves core's built-in `/metrics` encoder live).
const ZERO_RETENTION: &str =
    "the `module: prometheus` export instance sets settings.buffer_seconds: 0, \
     which retains no observations — every scrape would report empty quantiles while still paying \
     the recording cost. Name a positive retention window in seconds, or set \
     telemetry.enabled: false to disable /metrics";

/// The refusal of a bag that is not a JSON object (serde reads a struct from an array too).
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

/// serde's words for `e`, without the ` at line L column C` and input fragment sonic-rs appends: the
/// refusal is one line the host prefixes with the instance, the position in a bag the operator never
/// typed as one document says nothing, and the fragment would echo the bag.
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
    sanitize(&text)
}

/// Reads `bytes`, the settings bag.
///
/// # Errors
/// REFUSED `R_CONFIG`, one line: `settings: <serde's words>` for a malformed bag, the zero-retention
/// words for a window that retains nothing (set `telemetry.enabled: false` to disable `/metrics`).
pub(crate) fn check(bytes: &[u8]) -> Result<(), Fail> {
    let bag: Bag = sonic_rs::from_slice(bytes)
        .map_err(|e| Fail::refused_because(R_CONFIG, format!("settings: {}", words(&e))))?;
    if bytes.trim_ascii_start().first() != Some(&b'{') {
        return Err(Fail::refused_because(R_CONFIG, NOT_AN_OBJECT));
    }
    if bag.buffer_seconds == 0 {
        return Err(Fail::refused_because(R_CONFIG, ZERO_RETENTION));
    }
    Ok(())
}
