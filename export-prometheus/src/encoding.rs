// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Prometheus owns metric identifier normalization and text escaping.
#[cfg(test)]
use crate::custody::wipe;
use crate::custody::SecureString;

#[cfg(test)]
use crate::testmodel::{MetricFamily, MetricSample};

pub(super) fn sanitized(s: &str, colon: bool) -> String {
    let ok = |i: usize, c: char| {
        c.is_ascii_alphabetic() || c == '_' || (colon && c == ':') || (i > 0 && c.is_ascii_digit())
    };

    let mut out = SecureString::with_capacity(s.len());
    for (i, c) in s.chars().enumerate() {
        let c = if ok(i, c) { c } else { '_' };
        out.push(c);
    }
    out.into_string()
}

pub(super) fn escaped(s: &str, quotes: bool) -> String {
    let capacity = s.len().checked_mul(2).expect("metric escape size overflow");
    let mut out = SecureString::with_capacity(capacity);
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '"' if quotes => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.into_string()
}

/// The reference renderer's encoded copies (tests only), wiped on drop.
#[cfg(test)]
pub(super) struct Encoded(pub(super) Vec<MetricFamily>);

#[cfg(test)]
impl Drop for Encoded {
    fn drop(&mut self) {
        for family in &mut self.0 {
            wipe(&mut family.name);
            wipe(&mut family.kind);
            if let Some(help) = &mut family.help {
                wipe(help);
            }
            for sample in &mut family.samples {
                wipe(&mut sample.name);
                for (key, value) in &mut sample.labels {
                    wipe(key);
                    wipe(value);
                }
                wipe(&mut sample.value);
            }
        }
    }
}

#[cfg(test)]
pub(super) fn encode(families: &[MetricFamily], names: bool) -> Encoded {
    let name = |s: &str, colon| {
        if names {
            sanitized(s, colon)
        } else {
            s.to_owned()
        }
    };
    Encoded(
        families
            .iter()
            .map(|family| MetricFamily {
                name: name(&family.name, true),
                kind: family.kind.clone(),
                help: family.help.as_deref().map(|s| escaped(s, false)),
                samples: family
                    .samples
                    .iter()
                    .map(|sample| MetricSample {
                        name: name(&sample.name, true),
                        labels: sample
                            .labels
                            .iter()
                            .map(|(key, value)| (name(key, false), escaped(value, true)))
                            .collect(),
                        value: sample.value.clone(),
                    })
                    .collect(),
            })
            .collect(),
    )
}
