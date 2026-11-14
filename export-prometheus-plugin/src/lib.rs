// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The **prometheus export sink as a droppable busbar plugin** — the `cdylib` a signed tarball of
//! the sink carries (`kind: export`, alias `prometheus`): the logic crate re-exported whole, and its
//! door exported as this image's ONE symbol, `busbar_plugin_door` (`export_door!`).

// The cdylib build alone carries the one `#[unsafe(no_mangle)]` symbol the export macro emits, so
// unsafe is denied everywhere else and permitted only where that feature is on.
#![cfg_attr(not(feature = "dropped-in"), deny(unsafe_code))]

pub use busbar_export_prometheus::{door, ALIAS, DECLARES, MACRO_DOOR, NAME};

/// The exported door, behind `dropped-in` (the cdylib build only).
// busbar:request-path
#[cfg_attr(
    not(test),
    deny(
        clippy::disallowed_macros,
        clippy::disallowed_methods,
        clippy::disallowed_types,
        clippy::redundant_clone,
        clippy::format_push_string,
        clippy::needless_collect,
        clippy::or_fun_call,
        clippy::needless_pass_by_value,
        clippy::allow_attributes,
        clippy::allow_attributes_without_reason
    )
)]
#[cfg(feature = "dropped-in")]
mod exported {
    busbar_contract::export_door!(busbar_export_prometheus::door);
}
