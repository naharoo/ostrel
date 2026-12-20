//! The difference between two revisions of a contract: the breaking changes from the older to the newer under
//! the rules a push is checked by, and what differs structurally.
//!
//! A diff is of history and knows no live traffic, so it answers the worst case: every op of the older revision
//! is taken as in use, and an op the newer revision deletes is `RPC_DELETED`.

use std::collections::BTreeSet;

use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use ostrel_registry::breaking_changes::{BreakingChange, check_breaking_changes};
use ostrel_registry::latest_revisions::LatestRevisions;
use ostrel_registry::structural_diff::{StructuralDiff, structural_diff};

pub use ostrel_backend::types::RevisionNumber;

/// One breaking change from the older revision to the newer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BreakingEntry {
    /// The code of the rule, such as `FIELD_DELETED`.
    pub rule: &'static str,
    /// The element of the contract the change concerns.
    pub path: String,
    pub detail: String,
}

impl From<&BreakingChange> for BreakingEntry {
    fn from(change: &BreakingChange) -> Self {
        Self {
            rule: change.rule().code(),
            path: change.path.to_string(),
            detail: change.kind.to_string(),
        }
    }
}

/// What differs between revision `old` and revision `new` of a contract.
#[derive(Debug, Clone)]
pub struct RevisionDiff {
    pub new: RevisionNumber,
    pub old: RevisionNumber,
    /// The breaking changes from `old` to `new`, as a push of `new` over `old` would be refused for if every op
    /// of `old` were in use.
    pub breaking: Vec<BreakingEntry>,
    pub structural: StructuralDiff,
}

/// Why two revisions could not be compared.
#[derive(Debug, thiserror::Error)]
pub enum DiffError {
    #[error("the Backend could not be read: {0}")]
    Backend(#[from] BackendError),
    /// A revision's ops do not read under the node's config, so the rules cannot be run on it.
    #[error("revision {revision} does not read under the node's config: {cause}")]
    Unreadable {
        revision: RevisionNumber,
        cause: String,
    },
}

/// The difference from revision `old` to revision `new` of `package`; `None` when the node cannot read either
/// of them.
pub async fn diff_revisions(
    latest: &LatestRevisions,
    backend: &dyn Backend,
    package: &ContractPackage,
    new: RevisionNumber,
    old: RevisionNumber,
) -> Result<Option<RevisionDiff>, DiffError> {
    let Some(newer) = latest.admitted_revision(backend, package, new).await? else {
        return Ok(None);
    };
    let Some(older) = latest.admitted_revision(backend, package, old).await? else {
        return Ok(None);
    };
    let read = |revision, number| {
        latest
            .descriptors_of(revision)
            .map_err(|error| DiffError::Unreadable {
                revision: number,
                cause: error.to_string(),
            })
    };
    let older_descriptors = read(&older, old)?;
    let every_op_in_use: BTreeSet<OpId> = older_descriptors.ops().cloned().collect();
    let breaking =
        match check_breaking_changes(&older_descriptors, &read(&newer, new)?, &every_op_in_use) {
            Ok(_) => Vec::new(),
            Err(changes) => changes.as_slice().iter().map(BreakingEntry::from).collect(),
        };
    Ok(Some(RevisionDiff {
        new,
        old,
        breaking,
        structural: structural_diff(older.pool(), newer.pool(), package),
    }))
}

#[cfg(test)]
#[path = "contract_diff_test.rs"]
mod contract_diff_test;
