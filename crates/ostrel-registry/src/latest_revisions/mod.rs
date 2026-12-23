//! The latest revision of every contract as a node holds it, kept up to date from the Backend's change
//! sequence: on every `contracts` notification and on every poll.

mod loaded;
mod older;

use std::collections::{BTreeMap, BTreeSet};
use std::future;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use ostrel_backend::types::{
    Channel, ContractChange, ContractChanges, Event, EventStream, RevisionNumber, Seq,
};
use ostrel_backend::{Backend, BackendError, Clock, instant_after};
use ostrel_gateway_proto::identifiers::{ContractPackage, OpId};

use crate::ContractRules;
use crate::breaking_changes::{ContractDescriptors, ReadContractError};
use older::{CAPACITY, OlderRevisions};

pub use loaded::{
    InvalidOp, InvalidReason, LoadedOp, LoadedRevision, OpValidity, RevisionLoadError, ValidOp,
};

/// Why the ops of the revisions of a contract could not be listed.
#[derive(Debug, thiserror::Error)]
pub enum RevisionOpsError {
    /// A revision the Backend lists is gone or does not load, so its ops are not known.
    #[error("revision {revision} of the contract cannot be read to name its ops")]
    Unreadable { revision: RevisionNumber },
    #[error("backend: {0}")]
    Backend(#[from] BackendError),
}

/// The latest revisions a node holds, shared by every task of the node.
pub struct LatestRevisions {
    rules: Arc<ContractRules>,
    latest: RwLock<Arc<Snapshot>>,
    /// Revisions older than the latest that calls still use, read on first use, and the ones the node cannot
    /// read, so that a revision costs one Backend read while it is remembered.
    older: Mutex<OlderRevisions>,
}

/// A contract's new latest revision, or `None` when it was deleted or its latest revision does not load.
type LoadedChange = (ContractPackage, Option<Arc<LoadedRevision>>);

/// The latest revisions as of one point of the change sequence.
#[derive(Debug, Default)]
pub(crate) struct Snapshot {
    pub(crate) seq: Seq,
    pub(crate) contracts: BTreeMap<ContractPackage, Arc<LoadedRevision>>,
}

/// The outcome of a sync: the sequence the node is complete up to, and the revisions that did not load,
/// whose contracts the node no longer serves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Synced {
    pub seq: Seq,
    pub failed: Vec<RevisionLoadError>,
}

impl LatestRevisions {
    pub fn new(rules: Arc<ContractRules>) -> Self {
        Self {
            rules,
            latest: RwLock::new(Arc::new(Snapshot::default())),
            older: Mutex::new(OlderRevisions::new(CAPACITY)),
        }
    }

    pub(crate) fn snapshot(&self) -> Arc<Snapshot> {
        Arc::clone(&self.latest.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// The change sequence the node is complete up to.
    pub fn seq(&self) -> Seq {
        self.snapshot().seq
    }

    pub fn contract(&self, package: &ContractPackage) -> Option<Arc<LoadedRevision>> {
        self.snapshot().contracts.get(package).cloned()
    }

    /// The latest revision of every contract the node holds, in package order.
    pub fn contracts(&self) -> Vec<Arc<LoadedRevision>> {
        self.snapshot().contracts.values().cloned().collect()
    }

    /// `revision` read for the breaking-change rules, with the ops' policies resolved under the node's config.
    pub fn descriptors_of(
        &self,
        revision: &LoadedRevision,
    ) -> Result<ContractDescriptors, ReadContractError> {
        ContractDescriptors::read(
            revision.pool().clone(),
            &revision.meta().package,
            self.rules.policy(),
        )
    }

    /// The INVALID ops of all latest revisions, as the `ostrel_registry_invalid_ops` gauge reports them.
    pub fn invalid_op_count(&self) -> usize {
        self.snapshot()
            .contracts
            .values()
            .map(|revision| revision.invalid_op_count())
            .sum()
    }

    /// The valid ops of the latest revisions whose effective `forward_token` is true while the cluster has no
    /// payload encryption provider, in package and declaration order.
    pub fn unencrypted_token_forwarders(&self) -> Vec<OpId> {
        if self.rules.has_payload_encryption() {
            return Vec::new();
        }
        let snapshot = self.snapshot();
        snapshot
            .contracts
            .values()
            .flat_map(|revision| revision.ops())
            .filter(|op| {
                op.validity().is_valid()
                    && op.policy().is_some_and(|policy| policy.forward_token.value)
            })
            .map(|op| op.id().clone())
            .collect()
    }

    /// How many revisions older than the latest the node holds for calls that snapshotted them.
    pub fn older_revision_count(&self) -> usize {
        self.older_revisions().len()
    }

    /// Fetches the contracts changed after the sequence the node has seen and loads their latest revisions.
    /// When the Backend reports a sequence behind it, it has lost changes and lists every contract, which then
    /// replace everything the node held. Nothing changes when the Backend cannot be read.
    pub async fn sync(&self, backend: &dyn Backend) -> Result<Synced, BackendError> {
        let since = self.seq();
        let changes = backend.contracts(since).await?;
        let full = changes.seq < since;
        let (loaded, failed) = self.load_changes(&changes);
        self.apply(&changes, loaded, full);
        Ok(Synced {
            seq: self.seq(),
            failed,
        })
    }

    /// Keeps the node's revisions up to date until the returned future is dropped: syncs at once, on every
    /// `ContractsChanged` notification ahead of the node and every `poll_interval` of `clock`. A failed sync is
    /// logged and retried at the next poll; without notifications, polling alone keeps the node up to date.
    pub async fn follow(&self, backend: &dyn Backend, clock: &dyn Clock, poll_interval: Duration) {
        self.follow_announcing(backend, clock, poll_interval, || {})
            .await;
    }

    /// As [`follow`](Self::follow), and calls `announce` once, when the subscription is taken (or refused) and
    /// the first sync ran: from then on a write to the Backend reaches the node by notification.
    pub async fn follow_announcing(
        &self,
        backend: &dyn Backend,
        clock: &dyn Clock,
        poll_interval: Duration,
        announce: impl FnOnce(),
    ) {
        let mut notifications = if backend.capabilities().notifications {
            backend
                .subscribe(&[Channel::Contracts])
                .await
                .inspect_err(|error| {
                    tracing::warn!(%error, "no contracts notifications; relying on polling");
                })
                .ok()
        } else {
            None
        };
        let mut next_poll = instant_after(clock.now(), poll_interval);
        self.sync_or_log(backend).await;
        announce();
        loop {
            let mut notifications_ended = false;
            tokio::select! {
                () = until(clock, next_poll) => {
                    next_poll = instant_after(clock.now(), poll_interval);
                    self.sync_or_log(backend).await;
                }
                event = next_event(notifications.as_mut()) => {
                    if let Some(Event::ContractsChanged { seq }) = event {
                        if seq > self.seq() {
                            self.sync_or_log(backend).await;
                        }
                    } else {
                        notifications_ended = event.is_none();
                    }
                }
            }
            if notifications_ended {
                tracing::warn!("contracts notifications ended; relying on polling");
                notifications = None;
            }
        }
    }

    /// The revision a call snapshotted: the latest when it is that one, else the stored revision, loaded once.
    /// A revision the Backend no longer has, or that does not load, is served by the latest revision of its
    /// contract, which is compatible within the major version. `None` for a contract the node does not hold.
    pub async fn revision_for_call(
        &self,
        backend: &dyn Backend,
        package: &ContractPackage,
        number: RevisionNumber,
    ) -> Result<Option<Arc<LoadedRevision>>, BackendError> {
        let Some(latest) = self.contract(package) else {
            return Ok(None);
        };
        if latest.meta().revision == number {
            return Ok(Some(latest));
        }
        let older = self.older_revision(backend, package, number).await?;
        Ok(Some(older.unwrap_or(latest)))
    }

    /// The revision a call was admitted under, and no other: the latest when it is that one, else the stored
    /// revision, loaded once. `None` where the node cannot read it: the contract is not held, the Backend no
    /// longer has the revision, or what it has does not load. That answer is remembered like a loaded
    /// revision; a failed read of the Backend is not.
    pub async fn admitted_revision(
        &self,
        backend: &dyn Backend,
        package: &ContractPackage,
        number: RevisionNumber,
    ) -> Result<Option<Arc<LoadedRevision>>, BackendError> {
        let Some(latest) = self.contract(package) else {
            return Ok(None);
        };
        if latest.meta().revision == number {
            return Ok(Some(latest));
        }
        self.older_revision(backend, package, number).await
    }

    /// The ops of every revision the Backend holds of `package`: an op an older revision had and a later one
    /// dropped is still one a call under that revision may use. `Err` names the revision that cannot be read,
    /// whose ops therefore cannot be named.
    pub async fn ops_of_every_revision(
        &self,
        backend: &dyn Backend,
        package: &ContractPackage,
    ) -> Result<BTreeSet<OpId>, RevisionOpsError> {
        let mut ops = BTreeSet::new();
        for meta in backend.revisions(package).await? {
            let revision = self
                .admitted_revision(backend, package, meta.revision)
                .await?
                .ok_or(RevisionOpsError::Unreadable {
                    revision: meta.revision,
                })?;
            ops.extend(revision.ops().map(|op| op.id().clone()));
        }
        Ok(ops)
    }

    async fn older_revision(
        &self,
        backend: &dyn Backend,
        package: &ContractPackage,
        number: RevisionNumber,
    ) -> Result<Option<Arc<LoadedRevision>>, BackendError> {
        let key = (package.clone(), number);
        let began_at = {
            let older = self.older_revisions();
            if let Some(known) = older.get(&key) {
                return Ok(known);
            }
            older.generation()
        };
        let read = backend
            .revision(package, number)
            .await?
            .and_then(|revision| {
                LoadedRevision::load(&revision, &self.rules)
                    .inspect_err(|error| tracing::error!(%error, "a stored revision does not load"))
                    .ok()
            })
            .map(Arc::new);
        Ok(self.older_revisions().remember(key, read, began_at))
    }

    async fn sync_or_log(&self, backend: &dyn Backend) {
        if let Err(error) = self.sync(backend).await {
            tracing::warn!(%error, "contracts sync failed; retrying at the next poll");
        }
    }

    fn load_changes(
        &self,
        changes: &ContractChanges,
    ) -> (Vec<LoadedChange>, Vec<RevisionLoadError>) {
        let mut loaded = Vec::new();
        let mut failed = Vec::new();
        for change in &changes.changes {
            match change {
                ContractChange::Latest(revision) => {
                    match LoadedRevision::load(revision, &self.rules) {
                        Ok(revision) => {
                            log_invalid_ops(&revision);
                            loaded
                                .push((revision.meta().package.clone(), Some(Arc::new(revision))));
                        }
                        Err(error) => {
                            tracing::error!(%error, "the contract is not served");
                            loaded.push((error.package.clone(), None));
                            failed.push(error);
                        }
                    }
                }
                ContractChange::Deleted(package) => loaded.push((package.clone(), None)),
            }
        }
        (loaded, failed)
    }

    /// Applies loaded changes unless a concurrent sync already applied changes as recent.
    fn apply(&self, changes: &ContractChanges, loaded: Vec<LoadedChange>, full: bool) {
        let mut latest = self.latest.write().unwrap_or_else(PoisonError::into_inner);
        if !full && changes.seq <= latest.seq {
            return;
        }
        let mut contracts = if full {
            BTreeMap::new()
        } else {
            latest.contracts.clone()
        };
        let mut older = self.older_revisions();
        if full {
            older.clear();
        }
        for (package, revision) in loaded {
            if let Some(revision) = revision {
                contracts.insert(package, revision);
            } else {
                older.forget_package(&package);
                contracts.remove(&package);
            }
        }
        *latest = Arc::new(Snapshot {
            seq: changes.seq,
            contracts,
        });
    }

    fn older_revisions(&self) -> std::sync::MutexGuard<'_, OlderRevisions> {
        self.older.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The next notification, or never when there is no subscription.
async fn next_event(notifications: Option<&mut EventStream>) -> Option<Event> {
    match notifications {
        Some(stream) => future::poll_fn(|context| stream.as_mut().poll_next(context)).await,
        None => future::pending().await,
    }
}

fn log_invalid_ops(revision: &LoadedRevision) {
    for op in revision.ops() {
        for reason in op.validity().invalid_reasons() {
            tracing::error!(op = %op.id(), reason = ?reason, "op is INVALID under the current config");
        }
    }
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;

/// Waits until `clock` reads `instant`; never ends for no instant, which is one past the largest time there is.
async fn until(clock: &dyn Clock, instant: Option<ostrel_values::Ts>) {
    match instant {
        Some(instant) => clock.sleep_until(instant).await,
        None => future::pending().await,
    }
}
