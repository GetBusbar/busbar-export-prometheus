// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE SNAPSHOT CORE LENDS (IF §8.5): records, decoded in place and rendered as the Prometheus text
//! exposition.
//!
//! Each M_FAMILY holds a `FamilyRec` and nested records: one M_NAME, at most one M_HELP, and zero or
//! more M_SAMPLE records. Each M_SAMPLE holds a `SampleRec` followed by nested M_LABEL pairs.
//! The exposition spells the sample name from the family's name and the sample's role
//! (`_bucket`, `_sum`, `_count`), spells the bucket bound as `le` and the quantile as `quantile`, and
//! writes every number as a scrape reads it.

use busbar_plugin_sdk::export::{
    tag, FamilyRec, SampleRec, SAMPLE_BUCKET, SAMPLE_COUNT, SAMPLE_QUANTILE, SAMPLE_SUM,
    SAMPLE_VALUE, SCOPE_HOOKS, SCOPE_METRICS,
};
use busbar_plugin_sdk::fail::refused::R_INVALID;
use busbar_plugin_sdk::fail::Fail;
use busbar_plugin_sdk::records::{Rec, Records};
use busbar_plugin_sdk::secure::SecureVec;

use crate::exposition::Snapshot;

const STRAY_RECORD: &str = "the metric snapshot holds a record that is not a family";
const UNKNOWN_IN_FAMILY: &str = "a metric family holds a record that is not a name, help or sample";
const UNKNOWN_IN_SAMPLE: &str = "a metric sample holds a record that is not a label";
const NO_NAME: &str = "a metric family has no name";
const DUPLICATE_NAME: &str = "a metric family has more than one name";
const DUPLICATE_HELP: &str = "a metric family has more than one help record";
const BAD_ROLE: &str = "a metric sample has a role this sink does not know";

fn invalid(why: &'static str) -> Fail {
    Fail::refused_because(R_INVALID, why)
}

/// How many families, samples and labels `bytes` holds, a bucket or quantile sample counting its
/// bound as one more label, so the view's arenas are sized exactly.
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
                let (sample, tail): (SampleRec, &[u8]) = inner.pod_tail()?;
                let bound = matches!(sample.role, SAMPLE_BUCKET | SAMPLE_QUANTILE);
                labels += Records::new(tail).count() + usize::from(bound);
            }
        }
    }
    Ok((families, samples, labels))
}

/// The sample `rec` holds, added to `view`.
fn sample<'a>(view: &mut Snapshot<'a>, rec: &Rec<'a>) -> Result<(), Fail> {
    let (sample, tail): (SampleRec, &'a [u8]) = rec.pod_tail()?;
    let (suffix, bound) = match sample.role {
        SAMPLE_VALUE => ("", None),
        SAMPLE_QUANTILE => ("", Some("quantile")),
        SAMPLE_BUCKET => ("_bucket", Some("le")),
        SAMPLE_SUM => ("_sum", None),
        SAMPLE_COUNT => ("_count", None),
        _ => return Err(invalid(BAD_ROLE)),
    };
    for label in Records::new(tail) {
        let label = label?;
        if label.tag != tag::M_LABEL {
            return Err(invalid(UNKNOWN_IN_SAMPLE));
        }
        let (key, value) = label.pair()?;
        view.label(key, value);
    }
    if let Some(key) = bound {
        view.bound(key, sample.bound);
    }
    view.sample(suffix, sample.value);
    Ok(())
}

/// The exposition of the snapshot `bytes` for `scope`, in a buffer of exactly its size.
///
/// # Errors
/// A scope this sink did not declare answers an empty body, never a panic. REFUSED `R_INVALID` for bytes that are
/// not the snapshot records; FAILED `F_LIMIT` for an exposition larger than one answer.
pub(crate) fn render(scope: u32, bytes: &[u8]) -> Result<SecureVec, Fail> {
    let whole = match scope {
        SCOPE_METRICS => true,
        SCOPE_HOOKS => false,
        _ => return Ok(SecureVec::new()),
    };
    let (families, samples, labels) = counts(bytes)?;
    let mut view = Snapshot::with_capacity(whole, families, samples, labels);
    for family in Records::new(bytes) {
        let (head, tail): (FamilyRec, &[u8]) = family?.pod_tail()?;
        let (mut name, mut help) = (None, None);
        for inner in Records::new(tail) {
            let inner = inner?;
            match inner.tag {
                tag::M_NAME => {
                    if name.replace(inner.body).is_some() {
                        return Err(invalid(DUPLICATE_NAME));
                    }
                }
                tag::M_HELP => {
                    if help.replace(inner.body).is_some() {
                        return Err(invalid(DUPLICATE_HELP));
                    }
                }
                tag::M_SAMPLE => sample(&mut view, &inner)?,
                _ => return Err(invalid(UNKNOWN_IN_FAMILY)),
            }
        }
        view.family(head.kind, name.ok_or_else(|| invalid(NO_NAME))?, help);
    }
    view.render(crate::MAX_OUT)
}
