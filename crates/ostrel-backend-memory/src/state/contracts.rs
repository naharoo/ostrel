use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::BackendError;
use ostrel_backend::types::{
    ContractChange, ContractChanges, ContractDeletion, PutRevision, Retention, Revision,
    RevisionMeta, RevisionNumber, RevisionWrite, Seq,
};
use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};
use ostrel_values::Ts;

/// Contract revisions and the global contracts change sequence.
#[derive(Debug)]
pub(crate) struct ContractsState {
    seq: Seq,
    contracts: BTreeMap<ContractPackage, Contract>,
    retained: NonZeroU32,
    retained_for: Duration,
}

impl Default for ContractsState {
    fn default() -> Self {
        let retention = Retention::default();
        Self {
            seq: Seq::default(),
            contracts: BTreeMap::new(),
            retained: retention.revisions,
            retained_for: retention.revision_age,
        }
    }
}

/// A contract that has had at least one revision. Deleting it removes its revisions but keeps its last
/// revision number, so a revision number is never reused for other content.
#[derive(Debug)]
struct Contract {
    revisions: BTreeMap<RevisionNumber, Revision>,
    last_revision: RevisionNumber,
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
    #[error("the contracts change sequence is exhausted")]
    SeqExhausted,
    #[error("the revision numbers of contract {package} are exhausted")]
    RevisionsExhausted { package: ContractPackage },
}

impl From<ContractsError> for BackendError {
    fn from(error: ContractsError) -> Self {
        match error {
            ContractsError::Unknown { .. } => Self::Invalid {
                detail: error.to_string(),
            },
            ContractsError::SeqExhausted | ContractsError::RevisionsExhausted { .. } => {
                Self::Internal {
                    source: Box::new(error),
                }
            }
        }
    }
}

impl ContractsState {
    /// Keeps the latest `retention.revisions` revisions of a contract, and an older one for
    /// `retention.revision_age` after the revision that replaced it was pushed.
    pub(crate) fn keep(&mut self, retention: Retention) {
        self.retained = retention.revisions;
        self.retained_for = retention.revision_age;
    }

    /// Deletes up to `batch` revisions that are older than the retained count and whose bound has passed at
    /// `now`, the ones replaced earliest first; how many. The sequence does not move: a node holds only the
    /// latest revision of a contract, which a sweep never deletes.
    pub(crate) fn sweep(&mut self, now: Ts, batch: usize) -> usize {
        let retained = usize::try_from(self.retained.get()).unwrap_or(usize::MAX);
        let age = i64::try_from(self.retained_for.as_micros()).unwrap_or(i64::MAX);
        let mut due: Vec<(Ts, ContractPackage, RevisionNumber)> = Vec::new();
        for (package, contract) in &self.contracts {
            let beyond = contract.revisions.len().saturating_sub(retained);
            let replaced_by = contract.revisions.values().skip(1);
            for (old, replacement) in contract.revisions.values().zip(replaced_by).take(beyond) {
                let replaced_at = replacement.meta.pushed_at;
                if replaced_at.unix_micros().saturating_add(age) <= now.unix_micros() {
                    due.push((replaced_at, package.clone(), old.meta.revision));
                }
            }
        }
        due.sort();
        due.truncate(batch);
        for (_, package, revision) in &due {
            if let Some(contract) = self.contracts.get_mut(package) {
                contract.revisions.remove(revision);
            }
        }
        due.len()
    }

    /// Content equal to the latest revision's is checked before the sequence, so a replayed push is unchanged
    /// rather than a mismatch.
    pub(crate) fn put_revision(
        &mut self,
        w: RevisionWrite,
        expect_seq: Seq,
        now: Ts,
    ) -> Result<PutRevision, ContractsError> {
        let contract = self.contracts.get(&w.package);
        if let Some(latest) = contract
            .and_then(Contract::latest)
            .filter(|latest| latest.meta.content_hash == w.content_hash)
        {
            return Ok(PutRevision::Unchanged {
                revision: latest.meta.revision,
            });
        }
        if expect_seq != self.seq {
            return Ok(PutRevision::SeqMismatch { current: self.seq });
        }
        let seq = next_seq(self.seq)?;
        let revision = match contract {
            Some(contract) => contract.last_revision.next().map_err(|_exhausted| {
                ContractsError::RevisionsExhausted {
                    package: w.package.clone(),
                }
            })?,
            None => RevisionNumber::FIRST,
        };
        self.seq = seq;
        let contract = self
            .contracts
            .entry(w.package.clone())
            .or_insert_with(|| Contract {
                revisions: BTreeMap::new(),
                last_revision: revision,
                changed_at: seq,
            });
        contract.last_revision = revision;
        contract.changed_at = seq;
        contract
            .revisions
            .insert(revision, stored(w, revision, now));
        Ok(PutRevision::Written { seq, revision })
    }

    /// A deleted contract is checked before the sequence, so a replayed deletion is unchanged rather than a
    /// mismatch, and the sequence before use: `in_use` is asked only for a deletion that would be written, and
    /// the ops it names refuse it. `Written` names the revision that was latest.
    pub(crate) fn delete(
        &mut self,
        package: &ContractPackage,
        expect_seq: Seq,
        in_use: impl FnOnce() -> BTreeSet<OpId>,
    ) -> Result<ContractDeletion, ContractsError> {
        let current = self.seq;
        let contract = self
            .contracts
            .get_mut(package)
            .ok_or_else(|| ContractsError::Unknown {
                package: package.clone(),
            })?;
        if contract.revisions.is_empty() {
            return Ok(ContractDeletion::Decided(PutRevision::Unchanged {
                revision: contract.last_revision,
            }));
        }
        if expect_seq != current {
            return Ok(ContractDeletion::Decided(PutRevision::SeqMismatch {
                current,
            }));
        }
        let ops = in_use();
        if !ops.is_empty() {
            return Ok(ContractDeletion::InUse { ops });
        }
        let seq = next_seq(current)?;
        contract.revisions.clear();
        contract.changed_at = seq;
        let revision = contract.last_revision;
        self.seq = seq;
        Ok(ContractDeletion::Decided(PutRevision::Written {
            seq,
            revision,
        }))
    }

    /// A `since` ahead of the sequence means the caller saw changes this Backend no longer has, so it gets
    /// every contract rather than nothing.
    pub(crate) fn changes(&self, since: Seq) -> ContractChanges {
        let since = if since > self.seq { Seq::ZERO } else { since };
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

    pub(crate) fn revision(
        &self,
        package: &ContractPackage,
        revision: RevisionNumber,
    ) -> Option<Revision> {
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

fn next_seq(current: Seq) -> Result<Seq, ContractsError> {
    current
        .next()
        .map_err(|_exhausted| ContractsError::SeqExhausted)
}

fn stored(w: RevisionWrite, revision: RevisionNumber, pushed_at: Ts) -> Revision {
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
