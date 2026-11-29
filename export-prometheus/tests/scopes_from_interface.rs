// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The sink states its scopes through the export interface (`D_SCOPE`, written by `scope(Scope::..)`): it holds no
//! private scope number or scope table of its own.

use std::path::Path;

fn source(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(name);
    std::fs::read_to_string(&path).expect("a source file of this package")
}

#[test]
fn no_source_holds_a_private_scope_number() {
    for name in ["lib.rs", "snapshot.rs"] {
        let text = source(name);
        for line in text.lines().filter(|l| !l.trim_start().starts_with("//")) {
            assert!(
                !line.contains("const SCOPE_"),
                "{name} defines its own scope const: {line}"
            );
            let arm = line.trim_start();
            assert!(
                !(arm.starts_with(|c: char| c.is_ascii_digit()) && arm.contains("=>")),
                "{name} matches a literal scope number: {line}"
            );
        }
    }
}

#[test]
fn every_scope_is_the_interfaces_and_an_undeclared_one_answers_empty() {
    let snapshot = source("snapshot.rs");
    assert!(snapshot.contains("Scope::METRICS =>") && snapshot.contains("Scope::HOOKS =>"));
    assert!(snapshot.contains("_ => return Ok(SecureVec::new())"));
    let lib = source("lib.rs");
    assert!(lib.contains(".scope(Scope::METRICS") && lib.contains(".scope(Scope::HOOKS"));
}
