// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Prometheus owns metric identifier normalization, text escaping and number spelling.
//!
//! Each function appends what the exposition writes to the view's own wiping buffer. The first two
//! write nothing, and answer `false`, for bytes that are that spelling already: the view then
//! renders them from where they are.
use std::io::Write as _;

use busbar_plugin_sdk::secure::SecureVec;

/// The bytes a label value escapes.
pub(super) const LABEL: &[u8] = b"\n\\\"";
/// The bytes a help text escapes.
pub(super) const HELP: &[u8] = b"\n\\";
/// Hook exposition identifier (`family` name or `label` key under `/metrics/hooks`): preserves
/// dots, hyphens and leading digits as handed, while replacing invalid UTF-8 with U+FFFD and
/// rewriting ASCII control bytes (including `\n`/`\r`) and Prometheus structural delimiters
/// (`#`, `{`, `}`, `=`, `"`, `,`, space) to `_` so a hook cannot inject exposition lines or break syntax.
/// Callers pass non-empty bytes (enforced by `snapshot::render`).
pub(super) fn hook_identifier(out: &mut SecureVec, bytes: &[u8]) -> bool {
    let bad = |b: u8| {
        b < 0x20 || b == 0x7f || matches!(b, b' ' | b'#' | b'{' | b'}' | b'=' | b'"' | b',')
    };
    if std::str::from_utf8(bytes).is_ok() && !bytes.iter().any(|&b| bad(b)) {
        return false;
    }
    for chunk in bytes.utf8_chunks() {
        for b in chunk.valid().as_bytes() {
            if bad(*b) {
                out.extend_from_slice(b"_");
            } else {
                out.extend_from_slice(&[*b]);
            }
        }
        if !chunk.invalid().is_empty() {
            out.extend_from_slice("\u{fffd}".as_bytes());
        }
    }
    true
}

/// `bytes` as a metric name (`colon`) or a label key: every character that is not legal where it
/// stands, and every sequence that is not UTF-8, becomes one `_`.
/// Callers pass non-empty bytes (enforced by `snapshot::render`).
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

/// `bytes` as text: every byte of `escapes` escaped (`\n`, `\\`, `\"`), every sequence that is not
/// UTF-8 read as one U+FFFD.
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

/// The magnitude below which every whole number is its own shortest decimal: 2^53.
const WHOLE: f64 = 9_007_199_254_740_992.0;

/// Magnitudes outside `[EXP_MIN, EXP_MAX)` use scientific notation so extreme IEEE values
/// (such as `1e300` or `5e-324`) stay compact instead of expanding to 300+ decimal digits.
const EXP_MIN: f64 = 1e-8;
const EXP_MAX: f64 = 1e22;

/// `v` as a Prometheus scrape reads it: `NaN`, `+Inf`, `-Inf`, else the shortest decimal that reads
/// back to the same number, using scientific notation outside `[1e-8, 1e22)` so extreme magnitudes
/// stay compact. A whole number below `2^53` (most counts) is written as the integer it is, which
/// is the same text for less work; `-0` is not one.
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
