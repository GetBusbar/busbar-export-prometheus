// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Ensures `serde_json` is absent from direct dependencies and test sources.

mod support;

use std::path::Path;

use support::{crates_depending_on, direct_dependencies, workspace_lock};

#[test]
fn no_crate_depends_on_serde_json() {
    let found = crates_depending_on(&workspace_lock(), "serde_json");
    assert!(found.is_empty(), "direct serde_json dependency: {found:?}");
}

fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("a source directory reads") {
        let path = entry.expect("a source entry reads").path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn no_test_names_serde_json() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    sources(&crate_dir.join("src"), &mut files);
    sources(&crate_dir.join("../testing"), &mut files);
    let mut found = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).expect("a source reads");
        for (n, line) in text.lines().enumerate() {
            let code = line.trim_start();
            if !code.starts_with("//") && code.contains("serde_json") {
                found.push(format!("{}:{}: {code}", file.display(), n + 1));
            }
        }
    }
    assert!(found.is_empty(), "serde_json named:\n{}", found.join("\n"));
}

fn lock_with(dependency: &str) -> String {
    format!(
        "[[package]]\nname = \"busbar-export-prometheus\"\nversion = \"1.6.0\"\n\
         dependencies = [\n \"serde\",\n \"{dependency}\",\n]\n\n\
         [[package]]\nname = \"busbar-export-prometheus-plugin\"\nversion = \"1.6.0\"\n\
         dependencies = [\n \"busbar-export-prometheus\",\n]\n"
    )
}

#[test]
fn a_direct_serde_json_dependency_is_reported() {
    for dependency in ["serde_json", "serde_json 1.0.157"] {
        assert_eq!(
            crates_depending_on(&lock_with(dependency), "serde_json"),
            ["busbar-export-prometheus"],
            "not reported: {dependency}"
        );
    }
    let clean = lock_with("sonic-rs");
    assert!(crates_depending_on(&clean, "serde_json").is_empty());
    assert_eq!(
        direct_dependencies(&clean, "busbar-export-prometheus"),
        ["serde", "sonic-rs"]
    );
}
