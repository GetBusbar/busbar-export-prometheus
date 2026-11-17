// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Reads direct dependencies from Cargo.lock, which resolves renames and every manifest table form.

/// The crates `package` depends on directly (runtime, dev, build and optional).
pub fn direct_dependencies(lock: &str, package: &str) -> Vec<String> {
    let name = format!("name = \"{package}\"");
    let entry = lock
        .split("[[package]]")
        .find(|entry| entry.lines().any(|line| line == name))
        .unwrap_or_else(|| panic!("the lock has no {package} entry"));
    entry
        .lines()
        .skip_while(|line| *line != "dependencies = [")
        .skip(1)
        .take_while(|line| *line != "]")
        .filter_map(|line| line.split('"').nth(1)?.split(' ').next())
        .map(str::to_owned)
        .collect()
}

/// This repository's crates that depend directly on `dependency`.
pub fn crates_depending_on(lock: &str, dependency: &str) -> Vec<&'static str> {
    [
        "busbar-export-prometheus",
        "busbar-export-prometheus-plugin",
    ]
    .into_iter()
    .filter(|krate| {
        direct_dependencies(lock, krate)
            .iter()
            .any(|name| name == dependency)
    })
    .collect()
}

pub fn workspace_lock() -> String {
    std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.lock"))
        .expect("the workspace lock reads")
}
