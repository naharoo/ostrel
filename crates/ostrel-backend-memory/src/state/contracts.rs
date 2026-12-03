use std::collections::BTreeMap;

use ostrel_backend::BackendError;
use ostrel_backend::types::{
    ContractChange, ContractChanges, PutRevision, Revision, RevisionMeta, RevisionWrite, Seq,
};
use ostrel_proto::identifiers::{ContractPackage, Ts};

/// Contract revisions and the global contracts change sequence.
#[derive(Debug, Default)]
pub(crate) struct ContractsState {
    seq: Seq,
    contracts: BTreeMap<ContractPackage, Contract>,
}

/// A contract that has had at least one revision. Deleting it removes its revisions but keeps its last
/// revision number, so a revision number is never reused for other content.
#[derive(Debug, Default)]
struct Contract {
    revisions: BTreeMap<u32, Revision>,
    last_revision: u32,
    changed_at: Seq,
}

impl Contract {
    fn latest(&self) -> Option<&Revision> {
        self.revisions.values().next_back()
    }

    fn change(&self, package: &ContractPackage) -> ContractChange {
        match self.latest() {
            Some(latest) => ContractChange::Latest(latest.clone()),
            None => ContractChange::Deleted(package.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ContractsError {
    #[error("contract {package} has never had a revision")]
    Unknown { package: ContractPackage },
}

impl From<ContractsError> for BackendError {
    fn from(error: ContractsError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

impl ContractsState {
    /// Content equal to the latest revision's is checked before the sequence, so a replayed push is unchanged
    /// rather than a mismatch.
    pub(crate) fn put_revision(
        &mut self,
        w: RevisionWrite,
        expect_seq: Seq,
        now: Ts,
    ) -> PutRevision {
        let latest = self.contracts.get(&w.package).and_then(Contract::latest);
        if let Some(latest) = latest.filter(|latest| latest.meta.content_hash == w.content_hash) {
            return PutRevision::Unchanged {
                revision: latest.meta.revision,
            };
        }
        if expect_seq != self.seq {
            return PutRevision::SeqMismatch { current: self.seq };
        }
        self.seq += 1;
        let seq = self.seq;
        let contract = self.contracts.entry(w.package.clone()).or_default();
        contract.last_revision += 1;
        contract.changed_at = seq;
        let revision = contract.last_revision;
        contract
            .revisions
            .insert(revision, stored(w, revision, now));
        PutRevision::Written { seq, revision }
    }

    /// A deleted contract is checked before the sequence, so a replayed deletion is unchanged rather than a
    /// mismatch. `Written` names the revision that was latest.
    pub(crate) fn delete(
        &mut self,
        package: &ContractPackage,
        expect_seq: Seq,
    ) -> Result<PutRevision, ContractsError> {
        let current = self.seq;
        let contract = self
            .contracts
            .get_mut(package)
            .ok_or_else(|| ContractsError::Unknown {
                package: package.clone(),
            })?;
        if contract.revisions.is_empty() {
            return Ok(PutRevision::Unchanged {
                revision: contract.last_revision,
            });
        }
        if expect_seq != current {
            return Ok(PutRevision::SeqMismatch { current });
        }
        self.seq += 1;
        contract.revisions.clear();
        contract.changed_at = self.seq;
        Ok(PutRevision::Written {
            seq: self.seq,
            revision: contract.last_revision,
        })
    }

    /// A `since` ahead of the sequence means the caller saw changes this Backend no longer has, so it gets
    /// every contract rather than nothing.
    pub(crate) fn changes(&self, since: Seq) -> ContractChanges {
        let since = if since > self.seq { 0 } else { since };
        let mut changed: Vec<(Seq, ContractChange)> = self
            .contracts
            .iter()
            .filter(|(_, contract)| contract.changed_at > since)
            .map(|(package, contract)| (contract.changed_at, contract.change(package)))
            .collect();
        changed.sort_by_key(|(changed_at, _)| *changed_at);
        ContractChanges {
            seq: self.seq,
            changes: changed.into_iter().map(|(_, change)| change).collect(),
        }
    }

    pub(crate) fn revision(&self, package: &ContractPackage, revision: u32) -> Option<Revision> {
        self.contracts
            .get(package)
            .and_then(|contract| contract.revisions.get(&revision))
            .cloned()
    }

    /// Oldest first.
    pub(crate) fn revisions(&self, package: &ContractPackage) -> Vec<RevisionMeta> {
        self.contracts.get(package).map_or_default(|contract| {
            contract
                .revisions
                .values()
                .map(|revision| revision.meta.clone())
                .collect()
        })
    }
}

fn stored(w: RevisionWrite, revision: u32, pushed_at: Ts) -> Revision {
    Revision {
        meta: RevisionMeta {
            package: w.package,
            revision,
            content_hash: w.content_hash,
            pushed_by: w.pushed_by,
            pushed_at,
            forced: w.forced,
            change_summary: w.change_summary,
        },
        descriptor_set: w.descriptor_set,
    }
}

#[cfg(test)]
#[path = "contracts_test.rs"]
mod contracts_test;
