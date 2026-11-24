// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE SNAPSHOT CORE LENDS (IF §8.5): records, decoded in place and rendered as the Prometheus text
//! exposition.
//!
//! One M_FAMILY per family: a `FamilyRec`, then nested M_NAME, M_HELP and M_SAMPLE*; each M_SAMPLE is a
//! `SampleRec` then nested M_LABEL pairs. A sample carries no name: the exposition spells it from the
//! family's name and the sample's role (`_bucket`, `_sum`, `_count`), spells the bucket bound as `le`
//! and the quantile as `quantile`, and writes every number as a scrape reads it.

use busbar_plugin_abi::export::{
    tag, FamilyRec, SampleRec, SAMPLE_BUCKET, SAMPLE_COUNT, SAMPLE_QUANTILE, SAMPLE_SUM,
    SAMPLE_VALUE, SCOPE_HOOKS, SCOPE_METRICS,
};
use busbar_plugin_abi::fail::refused::R_INVALID;
use busbar_plugin_abi::fail::Fail;
use busbar_plugin_abi::records::{Rec, Records};
use busbar_plugin_abi::secure::SecureVec;

use crate::exposition::{Snapshot, Suffix, BUCKET_BOUND_LABEL, QUANTILE_BOUND_LABEL};

const STRAY_RECORD: &str = "the metric snapshot holds a record that is not a family";
const UNKNOWN_IN_FAMILY: &str = "a metric family holds a record that is not a name, help or sample";
const UNKNOWN_IN_SAMPLE: &str = "a metric sample holds a record that is not a label";
const NO_NAME: &str = "a metric family has no name";
const BAD_ROLE: &str = "a metric sample has a role this sink does not know";

fn invalid(why: &'static str) -> Fail {
    Fail::refused_because(R_INVALID, why)
}

/// How many families, samples and labels `bytes` holds, a bound its role writes as a label
/// counted, so the view's arenas are sized exactly.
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
        SAMPLE_VALUE => (Suffix::None, None),
        SAMPLE_QUANTILE => (Suffix::None, Some(QUANTILE_BOUND_LABEL)),
        SAMPLE_BUCKET => (Suffix::Bucket, Some(BUCKET_BOUND_LABEL)),
        SAMPLE_SUM => (Suffix::Sum, None),
        SAMPLE_COUNT => (Suffix::Count, None),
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
                tag::M_NAME => name = Some(inner.body),
                tag::M_HELP => help = Some(inner.body),
                tag::M_SAMPLE => sample(&mut view, &inner)?,
                _ => return Err(invalid(UNKNOWN_IN_FAMILY)),
            }
        }
        view.family(head.kind, name.ok_or_else(|| invalid(NO_NAME))?, help);
    }
    view.render(crate::MAX_OUT)
}
