// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 Busbar Inc and contributors

//! The tests' own text model of a snapshot: one owned family per `# TYPE` block, every sample name and
//! value as the exposition spells it. The reference renderer (`reference_render`, the copy-everything
//! renderer the borrowed-view engine replaced) and the engine's tests are written over it; `snapshot`
//! (the records core builds) is what reaches the engine in production.

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MetricSample {
    pub name: String,
    pub labels: Vec<(String, String)>,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MetricFamily {
    pub name: String,
    pub kind: String,
    pub help: Option<String>,
    pub samples: Vec<MetricSample>,
}
