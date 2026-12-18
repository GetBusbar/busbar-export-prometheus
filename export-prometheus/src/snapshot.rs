// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! THE SNAPSHOT CORE LENDS (IF §8.5): families, read in place and rendered as the Prometheus text
//! exposition.
//!
//! Each family holds one name, at most one help, and zero or more samples. Each sample holds its role,
//! value and bound, followed by its labels. The exposition spells the sample name from the family's
//! name and the sample's role (`_bucket`, `_sum`, `_count`), spells the bucket bound as `le` and the
//! quantile as `quantile`, and writes every number as a scrape reads it.

use busbar_plugin_sdk::typed::export::{FamilyPart, Role, Sample, Scope, Snapshot as Lent};
use busbar_plugin_sdk::typed::{refused::R_INVALID, Fail, SecureVec};

use crate::exposition::Snapshot;

const STRAY_RECORD: &str = "the metric snapshot holds a record that is not a family";
const UNKNOWN_IN_FAMILY: &str = "a metric family holds a record that is not a name, help or sample";
const UNKNOWN_IN_SAMPLE: &str = "a metric sample holds a record that is not a label";
const NO_NAME: &str = "a metric family has no name";
const EMPTY_NAME: &str = "a metric family name is empty";
const EMPTY_LABEL_KEY: &str = "a metric label key is empty";
const DUPLICATE_NAME: &str = "a metric family has more than one name";
const DUPLICATE_HELP: &str = "a metric family has more than one help record";
const BAD_ROLE: &str = "a metric sample has a role this sink does not know";

fn invalid(why: &'static str) -> Fail {
    Fail::refused_because(R_INVALID, why)
}

/// How many families, samples and labels `snapshot` holds, a bucket or quantile sample counting its
/// bound as one more label, so the view's arenas are sized exactly.
fn counts(snapshot: Lent<'_>) -> Result<(usize, usize, usize), Fail> {
    let (mut families, mut samples, mut labels) = (0usize, 0usize, 0usize);
    for family in snapshot.families() {
        let Some(family) = family? else {
            return Err(invalid(STRAY_RECORD));
        };
        families += 1;
        for part in family.parts() {
            if let FamilyPart::Sample(sample) = part? {
                samples += 1;
                let bound = matches!(sample.role(), Role::Bucket | Role::Quantile);
                labels += sample.labels().count() + usize::from(bound);
            }
        }
    }
    Ok((families, samples, labels))
}

/// The sample added to `view`.
fn sample<'a>(view: &mut Snapshot<'a>, sample: Sample<'a>) -> Result<(), Fail> {
    let (suffix, bound) = match sample.role() {
        Role::Value => ("", None),
        Role::Quantile => ("", Some("quantile")),
        Role::Bucket => ("_bucket", Some("le")),
        Role::Sum => ("_sum", None),
        Role::Count => ("_count", None),
        Role::Unknown => return Err(invalid(BAD_ROLE)),
    };
    for label in sample.labels() {
        let Some((key, value)) = label? else {
            return Err(invalid(UNKNOWN_IN_SAMPLE));
        };
        if key.is_empty() {
            return Err(invalid(EMPTY_LABEL_KEY));
        }
        view.label(key, value);
    }
    if let Some(key) = bound {
        view.bound(key, sample.bound());
    }
    view.sample(suffix, sample.value())?;
    Ok(())
}

/// The exposition of the `snapshot` for `scope`, in a buffer of exactly its size.
///
/// # Errors
/// A scope this sink did not declare answers an empty body, never a panic. REFUSED `R_INVALID` for bytes that are
/// not the snapshot records; FAILED `F_LIMIT` for an exposition larger than one answer.
pub(crate) fn render(scope: Scope, snapshot: Lent<'_>) -> Result<SecureVec, Fail> {
    let whole = match scope {
        Scope::METRICS => true,
        Scope::HOOKS => false,
        _ => return Ok(SecureVec::new()),
    };
    let (families, samples, labels) = counts(snapshot)?;
    let mut view = Snapshot::with_capacity(whole, families, samples, labels);
    for family in snapshot.families() {
        let Some(family) = family? else {
            return Err(invalid(STRAY_RECORD));
        };
        let (mut name, mut help) = (None, None);
        for part in family.parts() {
            match part? {
                FamilyPart::Name(body) => {
                    if body.is_empty() {
                        return Err(invalid(EMPTY_NAME));
                    }
                    if name.replace(body).is_some() {
                        return Err(invalid(DUPLICATE_NAME));
                    }
                }
                FamilyPart::Help(body) => {
                    if help.replace(body).is_some() {
                        return Err(invalid(DUPLICATE_HELP));
                    }
                }
                FamilyPart::Sample(found) => sample(&mut view, found)?,
                FamilyPart::Other => return Err(invalid(UNKNOWN_IN_FAMILY)),
            }
        }
        view.family(family.kind(), name.ok_or_else(|| invalid(NO_NAME))?, help);
    }
    view.render(crate::MAX_OUT)
}
