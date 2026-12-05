//! The metrics of a node, and the one place their names, types and labels are spelled.

use std::time::Duration;

use ostrel_backend::BackendError;
use ostrel_backend::types::ExpiryKind;
use ostrel_proto::identifiers::{NodeId, OpId};

use crate::observation::{AttemptEnded, CallFinished};

/// The `Content-Type` a scraper reads the exposition as.
pub const CONTENT_TYPE: &str = "";

/// What `ostrel_build_info` reports about this node.
#[derive(Debug, Clone, Copy)]
pub struct BuildInfo<'a> {
    pub version: &'a str,
    pub protocol: &'a str,
}

/// Every metric a node exposes. A node holds one, shared by everything that measures.
#[derive(Debug)]
pub struct Metrics;

impl Metrics {
    /// `group_label` is `observability.metrics.group_label`: where it is false, `ostrel_attempts_total` has
    /// no `group` label.
    pub fn new(_node: NodeId, _group_label: bool, _build: &BuildInfo<'_>) -> Self {
        unimplemented!()
    }

    pub fn admission_observed(&self, _op: &OpId, _took: Duration) {
        unimplemented!()
    }

    pub fn deprecated_call_admitted(&self, _op: &OpId) {
        unimplemented!()
    }

    pub fn call_finished(&self, _finished: &CallFinished) {
        unimplemented!()
    }

    pub fn attempt_ended(&self, _ended: &AttemptEnded) {
        unimplemented!()
    }

    /// `entries` due entries of `kind` were claimed by one pass; a pass that claimed none adds nothing.
    pub fn reaper_claimed(&self, _kind: ExpiryKind, _entries: usize) {
        unimplemented!()
    }

    /// One Backend method call that took `took` and, where it failed, why.
    pub fn backend_request(
        &self,
        _method: &'static str,
        _took: Duration,
        _failure: Option<&BackendError>,
    ) {
        unimplemented!()
    }

    pub fn set_registry_invalid_ops(&self, _count: usize) {
        unimplemented!()
    }

    pub fn render(&self) -> String {
        unimplemented!()
    }
}

#[cfg(test)]
#[path = "metrics_test.rs"]
mod metrics_test;
