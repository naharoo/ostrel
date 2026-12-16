//! The deletion of a contract: all its revisions, once none of its ops is in use.

use ostrel_backend::types::PutRevision;
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::{ContractPackage, OpId};

use super::breaking::ops_in_use;
use super::{RevisionNumber, Seq};
use crate::latest_revisions::LatestRevisions;

/// A contract that was deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractDeleted {
    /// The last revision the contract had.
    pub revision: RevisionNumber,
    /// Whether this deletion removed the revisions; false when another node had deleted the contract by then.
    pub made: bool,
}

/// Why a contract was not deleted.
#[derive(Debug, thiserror::Error)]
pub enum DeleteError {
    #[error("no contract has this package")]
    NotFound,
    /// Ops of the contract have a live registration or a call that is not terminal.
    #[error("the contract's ops are in use")]
    InUse { ops: Vec<OpId> },
    /// Another node changed the contracts between this deletion's reads and its write twice in a row.
    #[error(
        "another push or deletion changed the contracts twice while this one ran (change sequence {current})"
    )]
    Conflict { current: Seq },
    #[error("backend: {0}")]
    Backend(#[from] BackendError),
}

/// Deletes every revision of `package`, expecting the change sequence it checked its ops' use against. When
/// another write got in first it checks again once, then gives up with [`DeleteError::Conflict`]. The contract is
/// gone from this node's latest revisions when the deletion returns, unless the node could not read the change
/// back: the deletion happened and must not be reported as failed, so the node follows it at its next sync.
pub async fn delete_contract(
    backend: &dyn Backend,
    revisions: &LatestRevisions,
    package: &ContractPackage,
) -> Result<ContractDeleted, DeleteError> {
    let mut rerun = false;
    loop {
        revisions.sync(backend).await?;
        let latest = revisions.contract(package).ok_or(DeleteError::NotFound)?;
        let ops: Vec<OpId> = latest.ops().map(|op| op.id().clone()).collect();
        let in_use = ops_in_use(backend, &ops).await?;
        if !in_use.is_empty() {
            return Err(DeleteError::InUse {
                ops: in_use.into_iter().collect(),
            });
        }
        match backend.delete_contract(package, revisions.seq()).await? {
            PutRevision::Written { revision, .. } => {
                return Ok(followed(backend, revisions, package, revision, true).await);
            }
            PutRevision::Unchanged { revision } => {
                return Ok(followed(backend, revisions, package, revision, false).await);
            }
            PutRevision::SeqMismatch { current } if rerun => {
                return Err(DeleteError::Conflict { current });
            }
            PutRevision::SeqMismatch { .. } => rerun = true,
        }
    }
}

/// The deletion once the Backend answered: this node follows it, and a failure to read it back is no failure of
/// the deletion.
async fn followed(
    backend: &dyn Backend,
    revisions: &LatestRevisions,
    package: &ContractPackage,
    revision: RevisionNumber,
    made: bool,
) -> ContractDeleted {
    if let Err(error) = revisions.sync(backend).await {
        tracing::warn!(%error, %package, "the deletion is not yet seen by this node; following the notification");
    }
    ContractDeleted { revision, made }
}

#[cfg(test)]
#[path = "deletion_test.rs"]
mod deletion_test;
