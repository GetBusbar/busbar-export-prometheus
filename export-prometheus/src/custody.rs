// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Wiping custody for the texts the request-path modules copy out of a snapshot. The wipes live
//! here, outside the request-path marker, so the marked modules name no `zeroize` item: they open
//! a buffer, hand a copied text back, or hand a decoded snapshot back, and what is wiped, and how, is
//! decided in this one place.

use std::borrow::Cow;

use busbar_contract::secure::SecureString;
use zeroize::Zeroize;

/// The snapshot read buffer: zeroed `u64` words (the 8-aligned layout `snapshot.read` writes
/// into), reserved once at their final size and wiped before they are freed. It hands out only a
/// slice, so it never grows.
pub(crate) struct Words(Vec<u64>);

impl std::ops::Deref for Words {
    type Target = [u64];
    fn deref(&self) -> &[u64] {
        &self.0
    }
}

impl std::ops::DerefMut for Words {
    fn deref_mut(&mut self) -> &mut [u64] {
        &mut self.0
    }
}

impl Drop for Words {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// A wiping word buffer of at least `bytes` bytes (zeroed, 8-aligned), or `None` when the
/// reservation fails. The one reservation is exact and the zero fill stays within it, so no block
/// is ever released unwiped.
pub(crate) fn words(bytes: usize) -> Option<Words> {
    let words = bytes.div_ceil(std::mem::size_of::<u64>());
    let mut buffer = Words(Vec::new());
    buffer.0.try_reserve_exact(words).ok()?;
    buffer.0.resize(words, 0);
    Some(buffer)
}

/// `bytes` read lossily as UTF-8 into a text sized for the worst case up front (an invalid
/// sequence of one or more bytes becomes one 3-byte U+FFFD), so the copy never grows and so never
/// frees an unwiped prefix of it; `None` when that size overflows. The text is handed to the view
/// that wipes it ([`cow`]).
pub(crate) fn lossy(bytes: &[u8]) -> Option<String> {
    let mut out = SecureString::with_capacity(bytes.len().checked_mul(3)?);
    for chunk in bytes.utf8_chunks() {
        out.push_str(chunk.valid());
        if !chunk.invalid().is_empty() {
            out.push(char::REPLACEMENT_CHARACTER);
        }
    }
    Some(out.into_string())
}

/// Wipe a text a view copied; a borrowed text stays its owner's to wipe.
pub(crate) fn cow(text: &mut Cow<'_, str>) {
    if let Cow::Owned(s) = text {
        s.zeroize();
    }
}

/// Wipe every text of the SDK's decoded snapshot families (the `unit`, which the exposition omits,
/// included).
pub(crate) fn families(families: &mut [busbar_contract::export_calls::Family]) {
    for f in families {
        f.name.zeroize();
        f.help.zeroize();
        f.unit.zeroize();
        for s in &mut f.samples {
            s.name.zeroize();
            s.labels.zeroize();
            s.value.zeroize();
        }
    }
}
