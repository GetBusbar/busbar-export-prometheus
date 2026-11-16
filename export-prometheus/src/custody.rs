// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Wiping custody for the texts the request-path modules copy out of a snapshot. The wipes live
//! here, outside the request-path marker, so the marked modules name no `zeroize` item: they open
//! a buffer, hand a copied text back, and what is wiped, and how, is decided in this one place.

use std::borrow::Cow;

use zeroize::Zeroize;

/// A text buffer that is wiped, whole capacity included, when it drops. A buffer is reserved at its
/// final size, so a write never grows it and a growth never frees an unwiped prefix.
pub(crate) struct SecureString(String);

impl SecureString {
    #[cfg(test)]
    pub(crate) const fn new() -> Self {
        Self(String::new())
    }

    pub(crate) fn with_capacity(n: usize) -> Self {
        Self(String::with_capacity(n))
    }

    pub(crate) fn push_str(&mut self, s: &str) {
        self.0.push_str(s);
    }

    pub(crate) fn push(&mut self, c: char) {
        self.0.push(c);
    }

    #[cfg(test)]
    pub(crate) fn capacity(&self) -> usize {
        self.0.capacity()
    }

    /// The text, taken out: the buffer left behind is empty, and the text is the caller's to wipe.
    pub(crate) fn into_string(mut self) -> String {
        std::mem::take(&mut self.0)
    }
}

impl std::ops::Deref for SecureString {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl Drop for SecureString {
    fn drop(&mut self) {
        self.0.zeroize();
    }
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

/// The reference renderer writes with `write!`.
#[cfg(test)]
impl std::fmt::Write for SecureString {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.push_str(s);
        Ok(())
    }
}
