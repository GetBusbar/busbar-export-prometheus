// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Ensures wiping custody goes only through `busbar_plugin_sdk::secure::SecureVec`.

mod support;

use std::path::{Path, PathBuf};

use support::{crates_depending_on, workspace_lock};

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("source directory reads") {
        let path = entry.expect("source entry reads").path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn no_crate_depends_on_a_wiping_crate_besides_the_abi() {
    let found = crates_depending_on(&workspace_lock(), "zeroize");
    assert!(found.is_empty(), "direct wiping dependency: {found:?}");
}

#[test]
fn a_direct_wiping_dependency_is_reported() {
    let lock = |plugin: &str| {
        format!(
            "[[package]]\nname = \"busbar-export-prometheus\"\n\
             dependencies = [\n \"busbar-plugin-sdk\",\n]\n\n\
             [[package]]\nname = \"busbar-export-prometheus-plugin\"\n\
             dependencies = [\n \"{plugin}\",\n]\n\n\
             [[package]]\nname = \"busbar-plugin-sdk\"\n\
             dependencies = [\n \"zeroize\",\n]\n"
        )
    };
    assert_eq!(
        crates_depending_on(&lock("zeroize"), "zeroize"),
        ["busbar-export-prometheus-plugin"]
    );
    assert!(crates_depending_on(&lock("busbar-plugin-sdk"), "zeroize").is_empty());
}

#[test]
fn the_sources_wipe_only_through_the_abi_secure_owner() {
    let mut files = Vec::new();
    sources(&Path::new(CRATE).join("src"), &mut files);
    assert!(!files.is_empty(), "no sources under {CRATE}/src");
    let mut found = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).expect("a source reads");
        for (n, line) in text.lines().enumerate() {
            let code = line.trim_start();
            if code.starts_with("//") {
                continue;
            }
            if code.contains("zeroize::") || code.contains(".zeroize()") {
                found.push(format!("{}:{}: {}", file.display(), n + 1, code));
            }
        }
    }
    assert!(
        found.is_empty(),
        "wipe outside busbar_plugin_sdk::secure:\n{}",
        found.join("\n")
    );
}
