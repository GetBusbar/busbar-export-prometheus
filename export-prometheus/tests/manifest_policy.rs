// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Ensures the manifests, `.busbar-ref`, Cargo.lock and deny.toml agree on dependency versions.

fn read(rel: &str) -> String {
    let path = format!("{}/../{rel}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path} does not read: {e}"))
}

/// The string value of `key` in a one-line table; the key may be quoted.
fn field<'a>(row: &'a str, key: &str) -> Option<&'a str> {
    let (_, value) = row
        .split_once(&format!("{key} = \""))
        .or_else(|| row.split_once(&format!("{key}\" = \"")))?;
    value.split('"').next()
}

fn version(text: &str) -> (u64, u64, u64) {
    let mut parts = text.split(['.', '-', '+']).map(|part| {
        part.parse::<u64>()
            .unwrap_or_else(|e| panic!("version {text:?}: {e}"))
    });
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(0);
    (major, minor, parts.next().unwrap_or(0))
}

/// Every `=x.y.z` row of the root `[workspace.dependencies]`, as (package, x.y.z).
fn exact_versions(manifest: &str) -> Vec<(&str, &str)> {
    manifest
        .lines()
        .skip_while(|line| *line != "[workspace.dependencies]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let (key, spec) = line.split_once(" = ")?;
            let required = if spec.starts_with('"') {
                spec.trim_matches('"')
            } else {
                field(spec, "version")?
            };
            let package = field(spec, "package").unwrap_or(key.trim_matches('"'));
            Some((package, required.strip_prefix('=')?))
        })
        .collect()
}

/// Every version-range ban of deny.toml, as (package, range).
fn banned_ranges(deny: &str) -> Vec<(&str, &str)> {
    deny.lines()
        .map(str::trim)
        .filter(|line| line.starts_with('{'))
        .filter_map(|line| field(line, "crate")?.split_once(':'))
        .collect()
}

fn in_range(exact: &str, range: &str) -> bool {
    if let Some(floor) = range.strip_prefix(">=") {
        version(exact) >= version(floor)
    } else if let Some(ceiling) = range.strip_prefix('<') {
        version(exact) < version(ceiling)
    } else {
        panic!("unread version range {range:?}")
    }
}

#[test]
fn no_ban_rejects_an_exact_workspace_version() {
    let (manifest, deny) = (read("Cargo.toml"), read("deny.toml"));
    let bans = banned_ranges(&deny);
    let mut checked = 0;
    let mut rejected = Vec::new();
    for (package, exact) in exact_versions(&manifest) {
        for (_, range) in bans.iter().filter(|(banned, _)| *banned == package) {
            checked += 1;
            if in_range(exact, range) {
                rejected.push(format!("{package} ={exact} is banned by {package}:{range}"));
            }
        }
    }
    assert!(checked > 0, "no exact workspace version has a range ban");
    assert!(rejected.is_empty(), "{}", rejected.join("\n"));
}

/// The SDK row and its ref selector, as (row, kind, value).
fn sdk_selector(manifest: &str) -> (&str, &str, &str) {
    let row = manifest
        .lines()
        .find(|line| line.starts_with("busbar-plugin-sdk = "))
        .expect("the SDK row");
    ["rev", "tag", "branch"]
        .into_iter()
        .find_map(|kind| Some((row, kind, field(row, kind)?)))
        .expect("the SDK row selects a ref")
}

#[test]
fn the_manifest_claims_a_rev_pin_only_for_a_rev() {
    let root = read("Cargo.toml");
    let (_, kind, _) = sdk_selector(&root);
    let member = read("export-prometheus/Cargo.toml");
    assert!(
        kind == "rev" || !member.contains("Pinned by git rev"),
        "the SDK row selects a {kind}, not a rev"
    );
}

/// `.busbar-ref` names the SDK row's ref, or the commit CI healed the checkout to.
#[test]
fn the_sdk_row_the_ref_file_and_the_lock_select_one_commit() {
    let (manifest, lock, selected) = (read("Cargo.toml"), read("Cargo.lock"), read(".busbar-ref"));
    let (row, kind, value) = sdk_selector(&manifest);

    let git = field(row, "git").expect("the SDK row names a git source");
    let engine = format!("source = \"git+{git}");
    let sources: Vec<&str> = lock.lines().filter(|l| l.starts_with(&engine)).collect();
    let source = *sources.first().expect("the lock has an engine source");
    assert!(
        sources.iter().all(|other| *other == source),
        "the lock holds two engine sources: {sources:?}"
    );
    let commit = source
        .strip_prefix(&format!("{engine}?{kind}={value}#"))
        .unwrap_or_else(|| panic!("{source} is not {kind} {value}"))
        .trim_end_matches('"');
    assert!(
        commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
        "{source} locks no commit"
    );

    let selected = selected.trim();
    assert!(
        selected == value || selected == commit,
        ".busbar-ref names {selected}, not {kind} {value} or its locked commit {commit}"
    );
}
