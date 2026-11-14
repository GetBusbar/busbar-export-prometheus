// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Prometheus owns metric identifier normalization and text escaping. Nothing is copied to
//! normalize: a name or value that is already wire-clean is lent as it came, and only text that
//! must change is built, into a buffer that is wiped when it drops.
use std::cmp::Ordering;
use std::fmt;
use std::ops::Deref;
use zeroize::Zeroizing;

/// Wire text: the input lent as it came, or the wiped-on-drop rewrite of it.
pub(crate) enum Text<'a> {
    Borrowed(&'a str),
    Owned(Zeroizing<String>),
}

impl Deref for Text<'_> {
    type Target = str;
    fn deref(&self) -> &str {
        match self {
            Self::Borrowed(s) => s,
            Self::Owned(s) => s.as_str(),
        }
    }
}

impl fmt::Display for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&**self, f)
    }
}

impl fmt::Debug for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl PartialEq for Text<'_> {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for Text<'_> {}

impl PartialOrd for Text<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Text<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        (**self).cmp(&**other)
    }
}

impl PartialEq<&str> for Text<'_> {
    fn eq(&self, other: &&str) -> bool {
        **self == **other
    }
}

impl PartialEq<String> for Text<'_> {
    fn eq(&self, other: &String) -> bool {
        **self == *other.as_str()
    }
}

/// One output character of a sanitized identifier: itself when the grammar allows it at `i`, else `_`.
fn sane(i: usize, c: char, colon: bool) -> char {
    if c.is_ascii_alphabetic() || c == '_' || (colon && c == ':') || (i > 0 && c.is_ascii_digit()) {
        c
    } else {
        '_'
    }
}

fn sanitized_chars(s: &str, colon: bool) -> impl Iterator<Item = char> + '_ {
    s.chars().enumerate().map(move |(i, c)| sane(i, c, colon))
}

pub(crate) fn sanitized(s: &str, colon: bool) -> Text<'_> {
    if s.chars().enumerate().all(|(i, c)| sane(i, c, colon) == c) {
        return Text::Borrowed(s);
    }
    // Every output character is one byte, so the reservation is whole.
    let mut out = Zeroizing::new(String::with_capacity(s.len()));
    for c in sanitized_chars(s, colon) {
        out.push(c);
    }
    Text::Owned(out)
}

fn needs_escape(c: char, quotes: bool) -> bool {
    matches!(c, '\n' | '\\') || (quotes && c == '"')
}

/// The byte length of [`escaped`]`(s, quotes)`, without building it.
pub(crate) fn escaped_len(s: &str, quotes: bool) -> usize {
    s.len() + s.chars().filter(|c| needs_escape(*c, quotes)).count()
}

pub(crate) fn escaped(s: &str, quotes: bool) -> Text<'_> {
    if !s.chars().any(|c| needs_escape(c, quotes)) {
        return Text::Borrowed(s);
    }
    let mut out = Zeroizing::new(String::with_capacity(escaped_len(s, quotes)));
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '"' if quotes => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    Text::Owned(out)
}

/// What an exposition normalizes: identifiers (`names`) and help/label-value text (`escape`).
#[derive(Clone, Copy)]
pub(crate) struct Mode {
    names: bool,
    escape: bool,
}

impl Mode {
    /// Written exactly as carried.
    #[cfg(test)]
    pub(crate) const RAW: Self = Self {
        names: false,
        escape: false,
    };
    /// The hook exposition: names verbatim, text escaped.
    pub(crate) const HOOKS: Self = Self {
        names: false,
        escape: true,
    };
    /// The host exposition: names sanitized, text escaped.
    pub(crate) const HOST: Self = Self {
        names: true,
        escape: true,
    };

    pub(crate) fn name(self, s: &str, colon: bool) -> Text<'_> {
        if self.names {
            sanitized(s, colon)
        } else {
            Text::Borrowed(s)
        }
    }

    /// The byte length of [`Self::name`], without building it.
    pub(crate) fn name_len(self, s: &str) -> usize {
        if self.names {
            s.chars().count()
        } else {
            s.len()
        }
    }

    /// Order of two family names as written on the wire.
    pub(crate) fn name_cmp(self, a: &str, b: &str) -> Ordering {
        if self.names {
            sanitized_chars(a, true).cmp(sanitized_chars(b, true))
        } else {
            a.cmp(b)
        }
    }

    pub(crate) fn text(self, s: &str, quotes: bool) -> Text<'_> {
        if self.escape {
            escaped(s, quotes)
        } else {
            Text::Borrowed(s)
        }
    }

    /// The byte length of [`Self::text`], without building it.
    pub(crate) fn text_len(self, s: &str, quotes: bool) -> usize {
        if self.escape {
            escaped_len(s, quotes)
        } else {
            s.len()
        }
    }
}

/// One sample line as the renderer reads it, whatever owns the text.
pub(crate) trait SampleSrc {
    fn name(&self) -> &str;
    fn value(&self) -> &str;
    fn label_count(&self) -> usize;
    fn labels(&self) -> impl Iterator<Item = (&str, &str)> + '_;
}

/// One family as the renderer reads it, whatever owns the text.
pub(crate) trait FamilySrc {
    type Sample: SampleSrc;
    fn name(&self) -> &str;
    fn kind(&self) -> &str;
    fn help(&self) -> Option<&str>;
    fn samples(&self) -> &[Self::Sample];
}

impl SampleSrc for busbar_contract::export_calls::Sample {
    fn name(&self) -> &str {
        &self.name
    }
    fn value(&self) -> &str {
        &self.value
    }
    fn label_count(&self) -> usize {
        self.labels.len()
    }
    fn labels(&self) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.labels.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }
}

impl FamilySrc for busbar_contract::export_calls::Family {
    type Sample = busbar_contract::export_calls::Sample;
    fn name(&self) -> &str {
        &self.name
    }
    /// A kind the contract does not name is `untyped`.
    fn kind(&self) -> &str {
        busbar_contract::export_calls::type_word(self.kind).unwrap_or("untyped")
    }
    fn help(&self) -> Option<&str> {
        self.help.as_deref()
    }
    fn samples(&self) -> &[Self::Sample] {
        &self.samples
    }
}

#[cfg(test)]
impl SampleSrc for busbar_contract::abi::sdk::MetricSample {
    fn name(&self) -> &str {
        &self.name
    }
    fn value(&self) -> &str {
        &self.value
    }
    fn label_count(&self) -> usize {
        self.labels.len()
    }
    fn labels(&self) -> impl Iterator<Item = (&str, &str)> + '_ {
        self.labels.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }
}

#[cfg(test)]
impl FamilySrc for busbar_contract::abi::sdk::MetricFamily {
    type Sample = busbar_contract::abi::sdk::MetricSample;
    fn name(&self) -> &str {
        &self.name
    }
    fn kind(&self) -> &str {
        &self.kind
    }
    fn help(&self) -> Option<&str> {
        self.help.as_deref()
    }
    fn samples(&self) -> &[Self::Sample] {
        &self.samples
    }
}
