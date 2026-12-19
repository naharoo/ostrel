use ostrel_backend::types::{RevisionNumber, Seq};
use ostrel_gateway_proto::canonical_descriptor_set::ContentHash;
use ostrel_gateway_proto::identifiers::OpId;

use crate::breaking_changes::BreakingChange;
use crate::schema_validation::IgnoredValidateRule;
use crate::semantic_rules::SemanticViolation;

/// A contract that passed every check.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckReport {
    pub content_hash: ContentHash,
    /// The latest revision it was checked against; `None` for a contract's first revision.
    pub previous: Option<RevisionNumber>,
    pub warnings: Vec<PushWarning>,
    /// In `OpId` order.
    pub removed_ops: Vec<OpId>,
    /// The breaking changes a forced push overrode.
    pub forced_changes: Vec<BreakingChange>,
}

/// An accepted push: the revision it wrote, or the latest revision when its content was already that.
#[derive(Debug, Clone, PartialEq)]
pub struct PushReport {
    pub revision: RevisionNumber,
    pub change: RevisionChange,
    pub checked: CheckReport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevisionChange {
    Written {
        seq: Seq,
    },
    /// The content equals the latest revision's: nothing was written.
    Unchanged,
}

/// A setting that is accepted but ignored.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PushWarning {
    #[error("{0}")]
    Semantic(SemanticViolation),
    #[error("{0}")]
    ValidateRuleIgnored(IgnoredValidateRule),
}

impl CheckReport {
    /// Whether the push overrode breaking changes, which makes its revision a forced one.
    pub fn is_forced(&self) -> bool {
        !self.forced_changes.is_empty()
    }

    /// What the revision changes, as stored with it.
    pub fn change_summary(&self) -> String {
        let Some(previous) = self.previous else {
            return "first revision".to_owned();
        };
        let mut summary = if self.is_forced() {
            let changes: Vec<String> = self
                .forced_changes
                .iter()
                .map(ToString::to_string)
                .collect();
            format!(
                "forced over {} breaking changes from revision {previous}: {}",
                changes.len(),
                changes.join("; ")
            )
        } else {
            format!("compatible with revision {previous}")
        };
        if !self.removed_ops.is_empty() {
            let removed: Vec<String> = self.removed_ops.iter().map(ToString::to_string).collect();
            summary.push_str("; removed ops: ");
            summary.push_str(&removed.join(", "));
        }
        summary
    }
}

#[cfg(test)]
#[path = "report_test.rs"]
mod report_test;
