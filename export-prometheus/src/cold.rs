// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The door's cold code, outside the request-path marker and called out of line: the words of a
//! failed snapshot read and the limits check's findings, each said once per refusal or check.

use busbar_contract::abi::sdk::life::Refusal;

/// A failed snapshot read's refusal: its `cause`, naming the snapshot `scope` it read.
#[cold]
pub(crate) fn read_refusal(cause: &'static str, scope: &'static str) -> Refusal {
    let mut words = String::with_capacity(cause.len() + scope.len() + 9);
    words.push_str(cause);
    words.push_str(" (scope ");
    words.push_str(scope);
    words.push(')');
    Refusal::failed(words)
}

/// The limits check's findings `lines` as the JSON array the host reads (empty when they would
/// not encode).
#[cold]
pub(crate) fn findings_json(lines: &[String]) -> Vec<u8> {
    let mut json = Vec::new();
    if serde_json::to_writer(&mut json, lines).is_err() {
        json.clear();
    }
    json
}
