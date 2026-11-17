// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Wiping custody for the texts the request-path modules copy out of a snapshot. Every copy is
//! owned by the ABI's shared wiping buffer (`busbar_plugin_abi::secure::SecureVec`), the one wiping
//! owner a plugin names: the marked modules open a buffer and hand a copied text back, and what is
//! wiped is decided in this one place.

use std::borrow::Cow;

use busbar_plugin_abi::secure::SecureVec;

/// A text buffer over the ABI's shared wiping buffer, which wipes it when it drops. A buffer is
/// reserved at its final size, so a write never grows it and a growth never frees an unwiped prefix.
/// Only `&str` and `char` are written, so its bytes are always UTF-8.
pub(crate) struct SecureString(SecureVec);

impl SecureString {
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self(SecureVec::new())
    }

    /// Aborts on allocation failure, as `String::with_capacity` does.
    pub(crate) fn with_capacity(n: usize) -> Self {
        Self(SecureVec::with_capacity(n).expect("metric text allocation"))
    }

    pub(crate) fn push_str(&mut self, s: &str) {
        self.0.extend_from_slice(s.as_bytes());
    }

    pub(crate) fn push(&mut self, c: char) {
        self.push_str(c.encode_utf8(&mut [0; 4]));
    }

    /// The bytes written.
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// The text's UTF-8 bytes.
    pub(crate) fn as_bytes(&self) -> &[u8] {
        self.0.as_slice()
    }

    #[cfg(test)]
    pub(crate) fn capacity(&self) -> usize {
        self.0.capacity()
    }

    /// The text, taken out without a copy: it is the caller's to wipe ([`cow`]).
    pub(crate) fn into_string(self) -> String {
        String::from_utf8(self.0.into_vec()).expect("only text is written")
    }
}

#[cfg(test)]
impl std::ops::Deref for SecureString {
    type Target = str;
    fn deref(&self) -> &str {
        std::str::from_utf8(self.as_bytes()).expect("only text is written")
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
        wipe(s);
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

/// Hand an owned text to the ABI's shared wiping buffer, which adopts it without a copy and wipes
/// it as it drops; `text` is left empty.
pub(crate) fn wipe(text: &mut String) {
    drop(SecureVec::from(std::mem::take(text).into_bytes()));
}
