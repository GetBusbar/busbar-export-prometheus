// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The settled data-format stack (DEP-3): the runtime reads full JSON with sonic-rs. serde_json may
//! appear only among the test dependencies, where `jsonschema` takes its values.

use std::path::Path;

/// The rows of the manifest's runtime `[dependencies]` table.
fn runtime_dependencies(manifest: &str) -> Vec<&str> {
    let mut rows = Vec::new();
    let mut runtime = false;
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            runtime = line == "[dependencies]";
            continue;
        }
        if runtime && !line.is_empty() && !line.starts_with('#') {
            rows.push(line);
        }
    }
    rows
}

#[test]
fn the_runtime_names_no_serde_json() {
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
            .expect("the manifest reads");
    let rows = runtime_dependencies(&manifest);
    assert!(!rows.is_empty(), "no runtime dependencies read");
    let json: Vec<&str> = rows
        .iter()
        .copied()
        .filter(|row| row.starts_with("serde_json"))
        .collect();
    assert!(json.is_empty(), "runtime serde_json: {json:?}");
}
