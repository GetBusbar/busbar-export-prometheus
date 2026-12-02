// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The **prometheus export sink as a droppable busbar plugin** — the `cdylib` a signed tarball of the
//! sink carries (`kind: export`, former name `prometheus`): the logic crate's header exported as this
//! image's ONE symbol, `busbar_plugin` (`export!`), when built with the `dropped-in` feature.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub use busbar_export_prometheus::PLUGIN;

#[cfg(feature = "dropped-in")]
busbar_plugin_sdk::export!(busbar_export_prometheus::PLUGIN);
