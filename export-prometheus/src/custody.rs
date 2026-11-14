// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Wiping custody for the texts the request-path modules copy out of a snapshot. The wipes live
//! here, outside the request-path marker, so the marked modules name no `zeroize` item: they open
//! a buffer, hand a copied text back, or hand a decoded snapshot back, and what is wiped, and how, is
//! decided in this one place.

use std::borrow::Cow;
use zeroize::{Zeroize, Zeroizing};

/// An empty wiping text with room for `capacity` bytes, reserved at once so growth never releases a
/// prior unwiped allocation.
pub(crate) fn text(capacity: usize) -> Zeroizing<String> {
    Zeroizing::new(String::with_capacity(capacity))
}

/// An empty wiping text that holds nothing.
pub(crate) fn empty() -> Zeroizing<String> {
    Zeroizing::new(String::new())
}

/// A wiping word buffer of at least `bytes` bytes (zeroed, 8-aligned), or `None` when the
/// reservation fails.
pub(crate) fn words(bytes: usize) -> Option<Zeroizing<Vec<u64>>> {
    let words = bytes.div_ceil(std::mem::size_of::<u64>());
    let mut buffer = Vec::new();
    buffer.try_reserve_exact(words).ok()?;
    buffer.resize(words, 0);
    Some(Zeroizing::new(buffer))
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
