// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! Prometheus owns metric identifier normalization and text escaping.
#[cfg(test)]
use busbar_contract::abi::sdk::{MetricFamily, MetricSample};
#[cfg(test)]
use zeroize::Zeroize;

pub(super) fn sanitized(s: &str, colon: bool) -> String {
    let ok = |i: usize, c: char| {
        c.is_ascii_alphabetic() || c == '_' || (colon && c == ':') || (i > 0 && c.is_ascii_digit())
    };

    let mut out = zeroize::Zeroizing::new(String::with_capacity(s.len()));
    for (i, c) in s.chars().enumerate() {
        let c = if ok(i, c) { c } else { '_' };
        busbar_contract::secure::append_str(&mut out, c.encode_utf8(&mut [0; 4]));
    }
    std::mem::take(&mut *out)
}

pub(super) fn escaped(s: &str, quotes: bool) -> String {
    let capacity = s.len().checked_mul(2).expect("metric escape size overflow");
    let mut out = zeroize::Zeroizing::new(String::with_capacity(capacity));
    for c in s.chars() {
        match c {
            '\n' => busbar_contract::secure::append_str(&mut out, "\\n"),
            '"' if quotes => busbar_contract::secure::append_str(&mut out, "\\\""),
            '\\' => busbar_contract::secure::append_str(&mut out, "\\\\"),
            c => busbar_contract::secure::append_str(&mut out, c.encode_utf8(&mut [0; 4])),
        }
    }
    std::mem::take(&mut *out)
}

/// The reference renderer's encoded copies (tests only), wiped on drop.
#[cfg(test)]
pub(super) struct Encoded(pub(super) Vec<MetricFamily>);

#[cfg(test)]
impl Drop for Encoded {
    fn drop(&mut self) {
        for family in &mut self.0 {
            family.name.zeroize();
            family.kind.zeroize();
            family.help.zeroize();
            for sample in &mut family.samples {
                sample.name.zeroize();
                sample.labels.zeroize();
                sample.value.zeroize();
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
