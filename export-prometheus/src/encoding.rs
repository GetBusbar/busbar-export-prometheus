// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Prometheus identifier normalization, text escaping, and number formatting.
//! `identifier` and `text` return `false` without writing when the input needs no transformation.
use std::io::Write as _;

use busbar_plugin_sdk::secure::SecureVec;

pub(super) const LABEL: &[u8] = b"\n\\\"";
pub(super) const HELP: &[u8] = b"\n\\";

/// Normalizes a non-empty metric name (`colon = true`) or label key, replacing illegal characters
/// and invalid UTF-8 sequences with `_`.
pub(super) fn identifier(out: &mut SecureVec, bytes: &[u8], colon: bool) -> bool {
    let legal = |b: u8, first: bool| {
        b.is_ascii_alphabetic()
            || b == b'_'
            || (colon && b == b':')
            || (!first && b.is_ascii_digit())
    };
    let Some(invalid) = bytes
        .iter()
        .enumerate()
        .position(|(i, &b)| !legal(b, i == 0))
    else {
        return false;
    };
    // The accepted prefix is ASCII, so the first invalid byte starts a new character or chunk.
    let (prefix, rest) = bytes.split_at(invalid);
    out.extend_from_slice(prefix);
    let mut first = prefix.is_empty();
    for chunk in rest.utf8_chunks() {
        for c in chunk.valid().chars() {
            let kept = u8::try_from(c).ok().filter(|&b| legal(b, first));
            out.extend_from_slice(&[kept.unwrap_or(b'_')]);
            first = false;
        }
        if !chunk.invalid().is_empty() {
            out.extend_from_slice(b"_");
            first = false;
        }
    }
    true
}

/// Escapes bytes in `escapes` and replaces invalid UTF-8 sequences with U+FFFD.
pub(super) fn text(out: &mut SecureVec, bytes: &[u8], escapes: &[u8]) -> bool {
    if std::str::from_utf8(bytes).is_ok() {
        let Some(at) = bytes.iter().position(|b| escapes.contains(b)) else {
            return false;
        };
        let (prefix, rest) = bytes.split_at(at);
        out.extend_from_slice(prefix);
        escape(out, rest, escapes);
        return true;
    }
    for chunk in bytes.utf8_chunks() {
        escape(out, chunk.valid().as_bytes(), escapes);
        if !chunk.invalid().is_empty() {
            out.extend_from_slice("\u{fffd}".as_bytes());
        }
    }
    true
}

fn escape(out: &mut SecureVec, mut rest: &[u8], escapes: &[u8]) {
    while let Some(at) = rest.iter().position(|b| escapes.contains(b)) {
        let escaped = [b'\\', if rest[at] == b'\n' { b'n' } else { rest[at] }];
        out.extend_from_slice(&rest[..at]);
        out.extend_from_slice(&escaped);
        rest = &rest[at + 1..];
    }
    out.extend_from_slice(rest);
}

/// Exact integer fast-path ceiling (`2^53`); excludes `-0.0`.
const WHOLE: f64 = 9_007_199_254_740_992.0;

/// Magnitudes outside `[EXP_MIN, EXP_MAX)` use scientific notation to avoid 300+ digit expansions.
const EXP_MIN: f64 = 1e-8;
const EXP_MAX: f64 = 1e22;

/// Formats `v` in Prometheus text format (`NaN`, `+Inf`, `-Inf`, or compact decimal/exponent).
pub(super) fn number(out: &mut SecureVec, v: f64) {
    let abs = v.abs();
    let written = if v.is_nan() {
        out.write_all(b"NaN")
    } else if v.is_infinite() {
        out.write_all(if v > 0.0 { b"+Inf" } else { b"-Inf" })
    } else if abs < WHOLE && v.fract() == 0.0 && (v != 0.0 || v.is_sign_positive()) {
        write!(out, "{}", v as i64)
    } else if v != 0.0 && !(EXP_MIN..EXP_MAX).contains(&abs) {
        write!(out, "{v:e}")
    } else {
        write!(out, "{v}")
    };
    written.expect("secure buffer allocation");
}
