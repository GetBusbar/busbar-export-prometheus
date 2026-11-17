// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE SETTINGS MIGRATION (IF §47, round 31): `open` and `check` both read the operator's bag through
//! [`bag`], so one reading serves the boot, a reload and an admin install, and the plugin needs no
//! engine upgrade to read an older bag.
//!
//! Every 1.x bag this sink ever accepted is the current one (`buffer_seconds`, `key_gauge_limit`), so
//! nothing converts today: [`Read::canonical`] is `None` and `Open::settled` writes nothing. A bag
//! this sink cannot read, an unknown setting included, is refused naming the setting.

use busbar_plugin_abi::fail::refused::R_CONFIG;
use busbar_plugin_abi::fail::Fail;

/// The per-key scrape-time projection bound, 2000 when omitted.
const DEFAULT_KEY_GAUGE_LIMIT: u64 = 2000;

/// The `settings:` an operator writes for this sink, field for field the configuration grammar's shape.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Bag {
    /// REQUIRED: the retention window of the rolling quantile summary, in seconds — positive.
    buffer_seconds: u64,
    #[serde(default = "default_key_gauge_limit")]
    key_gauge_limit: u64,
}

fn default_key_gauge_limit() -> u64 {
    DEFAULT_KEY_GAUGE_LIMIT
}

/// The zero-retention refusal, word for word as the configuration has always reported it.
const ZERO_RETENTION: &str =
    "the `module: prometheus` export instance sets settings.buffer_seconds: 0, \
     which retains no observations — every scrape would report empty quantiles while still paying \
     the recording cost. Name a positive retention window in seconds, or remove the instance to \
     turn metrics off";

/// serde's words for `e`, without the ` at line L column C` and input fragment sonic-rs appends: the
/// refusal is one line the host prefixes with the instance, the position in a bag the operator never
/// typed as one document says nothing, and the fragment would echo the bag.
fn words(e: &sonic_rs::Error) -> String {
    let text = e.to_string();
    if e.line() == 0 {
        return text;
    }
    let position = format!(" at line {} column {}", e.line(), e.column());
    text.match_indices(&position)
        .map(|(at, _)| at)
        .find(|&at| {
            let rest = &text[at + position.len()..];
            rest.is_empty() || rest.starts_with("\n\n\t")
        })
        .map_or_else(|| text.clone(), |at| text[..at].to_owned())
}

/// What the sink keeps of its settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The retention window of the rolling quantile summary, in seconds.
    pub buffer_seconds: u64,
    /// The per-key scrape-time projection bound.
    pub key_gauge_limit: u64,
}

/// A bag, read.
#[derive(Debug)]
pub struct Read {
    pub settings: Settings,
    /// The canonical bag, when the bag read was an older shape that converted; `None` = it was
    /// canonical already (core then writes nothing back).
    pub canonical: Option<Vec<u8>>,
}

/// Reads `bytes`, the settings bag in any shape this sink ever accepted.
///
/// # Errors
/// REFUSED `R_CONFIG`, one line: `settings: <serde's words>` for a malformed bag, the zero-retention
/// words for a window that retains nothing (omitting the instance is how collection is turned off).
pub fn bag(bytes: &[u8]) -> Result<Read, Fail> {
    let bag: Bag = sonic_rs::from_slice(bytes)
        .map_err(|e| Fail::refused_because(R_CONFIG, format!("settings: {}", words(&e))))?;
    if bag.buffer_seconds == 0 {
        return Err(Fail::refused_because(R_CONFIG, ZERO_RETENTION));
    }
    Ok(Read {
        settings: Settings {
            buffer_seconds: bag.buffer_seconds,
            key_gauge_limit: bag.key_gauge_limit,
        },
        canonical: None,
    })
}
