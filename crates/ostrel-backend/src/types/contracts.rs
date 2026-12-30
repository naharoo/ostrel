use std::fmt;
use std::num::NonZeroU32;

use bytes::Bytes;
use ostrel_gateway_proto::canonical_descriptor_set::ContentHash;
use std::collections::BTreeSet;

use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use ostrel_values::Ts;

/// The global contracts change sequence: 0 before the first change, advanced by one by every revision write
/// and contract deletion.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Seq(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SeqError {
    #[error("the contracts change sequence is exhausted")]
    Exhausted,
}

impl Seq {
    pub const ZERO: Self = Self(0);

    pub fn get(self) -> u64 {
        self.0
    }

    pub fn next(self) -> Result<Self, SeqError> {
        self.0.checked_add(1).map(Self).ok_or(SeqError::Exhausted)
    }
}

impl From<u64> for Seq {
    fn from(number: u64) -> Self {
        Self(number)
    }
}

impl fmt::Display for Seq {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// The number of a revision within its contract: 1 for the first, one more for each later one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RevisionNumber(NonZeroU32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RevisionNumberError {
    #[error("revision numbers start at 1")]
    Zero,
    #[error("the revision numbers of the contract are exhausted")]
    Exhausted,
}

impl RevisionNumber {
    pub const FIRST: Self = Self(NonZeroU32::MIN);

    pub fn get(self) -> u32 {
        self.0.get()
    }

    pub fn next(self) -> Result<Self, RevisionNumberError> {
        self.0
            .checked_add(1)
            .map(Self)
            .ok_or(RevisionNumberError::Exhausted)
    }
}

impl TryFrom<u32> for RevisionNumber {
    type Error = RevisionNumberError;

    fn try_from(number: u32) -> Result<Self, Self::Error> {
        NonZeroU32::new(number)
            .map(Self)
            .ok_or(RevisionNumberError::Zero)
    }
}

impl fmt::Display for RevisionNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// A revision to store: the canonical descriptor set of a contract with its content hash and push metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionWrite {
    pub package: ContractPackage,
    /// The content hash of `descriptor_set`.
    pub content_hash: ContentHash,
    pub descriptor_set: Bytes,
    /// The control-plane principal that pushed it.
    pub pushed_by: String,
    pub forced: bool,
    pub change_summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionMeta {
    pub package: ContractPackage,
    pub revision: RevisionNumber,
    pub content_hash: ContentHash,
    pub pushed_by: String,
    pub pushed_at: Ts,
    pub forced: bool,
    pub change_summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    pub meta: RevisionMeta,
    pub descriptor_set: Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PutRevision {
    Written {
        seq: Seq,
        revision: RevisionNumber,
    },
    /// The content hash equals the latest revision's: nothing was written.
    Unchanged {
        revision: RevisionNumber,
    },
    /// Another write advanced the sequence since the caller read it.
    SeqMismatch {
        current: Seq,
    },
}

/// What `delete_contract` did: the deletion, or why the contract was left as it is because of its ops' use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractDeletion {
    /// The deletion was decided as a revision write is, by the sequence the caller expected.
    Decided(PutRevision),
    /// Ops named by the caller have a live registration or a call that is not terminal; nothing was deleted and
    /// the sequence did not move. The Backend answers it only for a deletion that would otherwise have been
    /// written.
    InUse { ops: BTreeSet<OpId> },
    /// The deletion names more ops than a Backend that closes them for the deletion takes; nothing was done.
    TooManyOps { ops: usize, budget: usize },
}

/// What changed after a given sequence: the latest state of every contract that changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractChanges {
    /// The sequence the changes are complete up to; pass it as `since` next time.
    pub seq: Seq,
    pub changes: Vec<ContractChange>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractChange {
    Latest(Revision),
    Deleted(ContractPackage),
}

#[cfg(test)]
#[path = "contracts_test.rs"]
mod contracts_test;
