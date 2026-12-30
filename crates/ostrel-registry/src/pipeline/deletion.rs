//! The deletion of a contract: all its revisions, once none of the ops of any revision is in use.

use ostrel_backend::types::{ContractDeletion, PutRevision};
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};

use super::{RevisionNumber, Seq};
use crate::latest_revisions::{LatestRevisions, RevisionOpsError};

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
    /// The Backend takes no deletion of this many ops.
    #[error("a deletion of {ops} ops is more than the {budget} that its closures are bounded for")]
    TooManyOps { ops: usize, budget: usize },
    /// Another node changed the contracts between this deletion's reads and its write twice in a row.
    #[error(
        "another push or deletion changed the contracts twice while this one ran (change sequence {current})"
    )]
    Conflict { current: Seq },
    /// A revision of the contract cannot be read, so the ops it has are not known and their use cannot be checked.
    #[error("revision {revision} of the contract cannot be read to name its ops")]
    UnreadableRevision { revision: RevisionNumber },
    #[error("backend: {0}")]
    Backend(#[from] BackendError),
}

impl From<RevisionOpsError> for DeleteError {
    fn from(error: RevisionOpsError) -> Self {
        match error {
            RevisionOpsError::Unreadable { revision } => Self::UnreadableRevision { revision },
            RevisionOpsError::Backend(error) => Self::Backend(error),
        }
    }
}

/// Deletes every revision of `package` in one step with the check of its ops' use, which the Backend makes at
/// the change sequence this node holds. When another write got in first it reads the ops again once, then gives up with [`DeleteError::Conflict`]. The contract is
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
        revisions.contract(package).ok_or(DeleteError::NotFound)?;
        let ops = revisions.ops_of_every_revision(backend, package).await?;
        match backend
            .delete_contract(package, revisions.seq(), &ops)
            .await?
        {
            ContractDeletion::InUse { ops } => {
                return Err(DeleteError::InUse {
                    ops: ops.into_iter().collect(),
                });
            }
            ContractDeletion::TooManyOps { ops, budget } => {
                return Err(DeleteError::TooManyOps { ops, budget });
            }
            ContractDeletion::Decided(PutRevision::Written { revision, .. }) => {
                return Ok(followed(backend, revisions, package, revision, true).await);
            }
            ContractDeletion::Decided(PutRevision::Unchanged { revision }) => {
                return Ok(followed(backend, revisions, package, revision, false).await);
            }
            ContractDeletion::Decided(PutRevision::SeqMismatch { current }) if rerun => {
                return Err(DeleteError::Conflict { current });
            }
            ContractDeletion::Decided(PutRevision::SeqMismatch { .. }) => rerun = true,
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
