// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE SNAPSHOT CORE LENDS (IF §8.5): records, decoded in place and rendered as the Prometheus text
//! exposition.
//!
//! One M_FAMILY per family: a `FamilyRec`, then nested M_NAME, M_HELP and M_SAMPLE*; each M_SAMPLE is a
//! `SampleRec` then nested M_LABEL pairs. A sample carries no name: this sink spells it from the family's
//! name and the sample's role (`_bucket`, `_sum`, `_count`), spells the bucket bound as `le` and the
//! quantile as `quantile`, and writes every number as a scrape reads it. Texts are borrowed from the
//! lent bytes; only a text that is not UTF-8, or that a role spells, is copied, and the view wipes it.

use std::borrow::Cow;
use std::fmt::Write as _;

use busbar_plugin_abi::export::{
    tag, FamilyRec, SampleRec, FAMILY_COUNTER, FAMILY_GAUGE, FAMILY_HISTOGRAM, FAMILY_SUMMARY,
    SAMPLE_BUCKET, SAMPLE_COUNT, SAMPLE_QUANTILE, SAMPLE_SUM, SAMPLE_VALUE, SCOPE_HOOKS,
    SCOPE_METRICS,
};
use busbar_plugin_abi::fail::refused::{R_INVALID, R_UNSUPPORTED};
use busbar_plugin_abi::fail::Fail;
use busbar_plugin_abi::records::{Rec, Records};

use crate::custody::{self, SecureString};
use crate::exposition::{self, Snapshot};

const UNKNOWN_SCOPE: &str = "not a scope this sink serves (only the metrics and hooks scopes)";
const STRAY_RECORD: &str = "the metric snapshot holds a record that is not a family";
const UNKNOWN_IN_FAMILY: &str = "a metric family holds a record that is not a name, help or sample";
const UNKNOWN_IN_SAMPLE: &str = "a metric sample holds a record that is not a label";
const NO_NAME: &str = "a metric family has no name";
const BAD_ROLE: &str = "a metric sample has a role this sink does not know";
const NO_MEMORY: &str = "the sink could not size a text copy of the snapshot";

/// A bound or a sample value as a Prometheus scrape reads it: `NaN`, `+Inf`, `-Inf`, else the shortest
/// decimal that reads back to the same number.
fn number(v: f64) -> String {
    if v.is_nan() {
        "NaN".into()
    } else if v == f64::INFINITY {
        "+Inf".into()
    } else if v == f64::NEG_INFINITY {
        "-Inf".into()
    } else {
        let mut s = String::with_capacity(24);
        // A write to a String cannot fail.
        let _ = write!(s, "{v}");
        s
    }
}

/// The family kind's word in `# TYPE`.
const fn kind_word(kind: u32) -> &'static str {
    match kind {
        FAMILY_COUNTER => "counter",
        FAMILY_GAUGE => "gauge",
        FAMILY_HISTOGRAM => "histogram",
        FAMILY_SUMMARY => "summary",
        _ => "untyped",
    }
}

/// `bytes` as text: borrowed when UTF-8, else a lossy wiping copy.
fn lossy(bytes: &[u8]) -> Result<Cow<'_, str>, Fail> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(Cow::Borrowed(text)),
        Err(_) => custody::lossy(bytes).map(Cow::Owned).ok_or_else(|| {
            Fail::failed_because(busbar_plugin_abi::fail::failed::F_LIMIT, NO_MEMORY)
        }),
    }
}

fn invalid(why: &'static str) -> Fail {
    Fail::refused_because(R_INVALID, why)
}

/// What one family's records hold, before its samples.
struct Head<'a> {
    kind: u32,
    name: &'a [u8],
    help: Option<&'a [u8]>,
    samples: Records<'a>,
}

/// The family `rec` holds: its kind, name and help, and the records its samples are read from.
fn head<'a>(rec: &Rec<'a>) -> Result<Head<'a>, Fail> {
    let (family, tail): (FamilyRec, &[u8]) = rec.pod_tail()?;
    let (mut name, mut help) = (None, None);
    for inner in Records::new(tail) {
        let inner = inner?;
        match inner.tag {
            tag::M_NAME => name = Some(inner.body),
            tag::M_HELP => help = Some(inner.body),
            tag::M_SAMPLE => {}
            _ => return Err(invalid(UNKNOWN_IN_FAMILY)),
        }
    }
    Ok(Head {
        kind: family.kind,
        name: name.ok_or_else(|| invalid(NO_NAME))?,
        help,
        samples: Records::new(tail),
    })
}

/// How many families, samples and labels `bytes` holds, so the view's arenas are sized exactly.
fn counts(bytes: &[u8]) -> Result<(usize, usize, usize), Fail> {
    let (mut families, mut samples, mut labels) = (0usize, 0usize, 0usize);
    for rec in Records::new(bytes) {
        let rec = rec?;
        if rec.tag != tag::M_FAMILY {
            return Err(invalid(STRAY_RECORD));
        }
        families += 1;
        let (_, tail): (FamilyRec, &[u8]) = rec.pod_tail()?;
        for inner in Records::new(tail) {
            let inner = inner?;
            if inner.tag == tag::M_SAMPLE {
                samples += 1;
                let (_, label_bytes): (SampleRec, &[u8]) = inner.pod_tail()?;
                labels += Records::new(label_bytes).count();
            }
        }
    }
    Ok((families, samples, labels))
}

/// The view of `bytes`, every identifier normalized when `names`.
fn view(bytes: &[u8], names: bool) -> Result<Snapshot<'_>, Fail> {
    let (families, samples, labels) = counts(bytes)?;
    // The labels a role adds (`le`, `quantile`) are not in the lent bytes.
    let mut out = Snapshot::with_capacity(names, families, samples, labels.saturating_add(samples));
    for rec in Records::new(bytes) {
        let rec = rec?;
        let head = head(&rec)?;
        let name = lossy(head.name)?;
        let help = head.help.map(lossy).transpose()?;
        out.family(name.clone(), kind_word(head.kind), help);
        for inner in head.samples {
            let inner = inner?;
            if inner.tag != tag::M_SAMPLE {
                continue;
            }
            sample(&mut out, &name, &inner)?;
        }
    }
    Ok(out)
}

/// One sample of the family `name`, added to the last family of `out`.
fn sample<'a>(out: &mut Snapshot<'a>, name: &Cow<'a, str>, rec: &Rec<'a>) -> Result<(), Fail> {
    let (s, tail): (SampleRec, &'a [u8]) = rec.pod_tail()?;
    let spelled: Cow<'a, str> = match s.role {
        SAMPLE_VALUE | SAMPLE_QUANTILE => name.clone(),
        SAMPLE_BUCKET => Cow::Owned(format!("{name}_bucket")),
        SAMPLE_SUM => Cow::Owned(format!("{name}_sum")),
        SAMPLE_COUNT => Cow::Owned(format!("{name}_count")),
        _ => return Err(invalid(BAD_ROLE)),
    };
    out.sample(spelled);
    for label in Records::new(tail) {
        let label = label?;
        if label.tag != tag::M_LABEL {
            return Err(invalid(UNKNOWN_IN_SAMPLE));
        }
        let (key, value) = label.pair()?;
        out.label(Cow::Borrowed(key), lossy(value)?);
    }
    match s.role {
        SAMPLE_BUCKET => out.label(Cow::Borrowed("le"), Cow::Owned(number(s.bound))),
        SAMPLE_QUANTILE => out.label(Cow::Borrowed("quantile"), Cow::Owned(number(s.bound))),
        _ => {}
    }
    out.value(Cow::Owned(number(s.value)));
    Ok(())
}

/// The exposition of the snapshot `bytes` for `scope`, in a buffer of exactly its size.
///
/// # Errors
/// REFUSED `R_UNSUPPORTED` for a scope this sink did not declare; REFUSED `R_INVALID` for bytes that are
/// not the snapshot records.
pub(crate) fn render(scope: u32, bytes: &[u8]) -> Result<SecureString, Fail> {
    let names = match scope {
        SCOPE_METRICS => true,
        SCOPE_HOOKS => false,
        _ => return Err(Fail::refused_because(R_UNSUPPORTED, UNKNOWN_SCOPE)),
    };
    let mut snapshot = view(bytes, names)?;
    let plan = if names {
        exposition::whole(&mut snapshot)
    } else {
        exposition::hooks(&mut snapshot)
    };
    let len = plan.len();
    let mut out = SecureString::with_capacity(len);
    plan.write(&mut out);
    debug_assert_eq!(out.len(), len);
    Ok(out)
}
