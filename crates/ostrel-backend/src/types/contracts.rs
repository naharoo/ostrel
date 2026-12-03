use bytes::Bytes;
use ostrel_proto::identifiers::{ContractPackage, Ts};

/// The global contracts change sequence, advanced by every revision write and contract deletion.
pub type Seq = u64;

/// A revision to store: the canonical descriptor set of a contract with its content hash and push metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionWrite {
    pub package: ContractPackage,
    /// `"sha256:"` + hex of `descriptor_set`.
    pub content_hash: String,
    pub descriptor_set: Bytes,
    /// The control-plane principal that pushed it.
    pub pushed_by: String,
    pub forced: bool,
    pub change_summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionMeta {
    pub package: ContractPackage,
    /// Starts at 1 per contract.
    pub revision: u32,
    pub content_hash: String,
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
        revision: u32,
    },
    /// The content hash equals the latest revision's: nothing was written.
    Unchanged {
        revision: u32,
    },
    /// Another write advanced the sequence since the caller read it.
    SeqMismatch {
        current: Seq,
    },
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
