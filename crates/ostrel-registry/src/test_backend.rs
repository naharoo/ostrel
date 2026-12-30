//! A Backend fake for the registry's unit tests: contracts as the Backend port specifies them, membership and
//! calls as plain fixtures, notifications on the `contracts` channel, and every other method refused.
//!
//! The registry may not depend on a Backend adapter, so its tests use this fake instead of the in-memory Backend.

use std::collections::{BTreeMap, BTreeSet};
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use futures_core::Stream;
use ostrel_backend::types::{
    Admission, AppendResult, AttemptProgress, AttemptResult, AttemptState, AuditEvent, AuditFilter,
    CallFilter, CallRecord, CallSelector, CallState, CallStatus, CallSummary, CallsShown,
    CancelRequest, CancelResult, Capabilities, Channel, ClaimId, ClaimRequest, Claimed,
    ClusterCounts, Completion, ContractChange, ContractChanges, ContractDeletion, Cursor,
    DedupRecord, Deregistration, DispatchSpec, DispatchedClaim, Event, EventStream, Expired,
    ExpiryId, ExpiryKind, GroupInfo, LeaseState, LocalClaim, NewCall, Next, NodeInfo, Page, Paged,
    PutRevision, RegFilter, RegRenewal, Registration, RegistrationInfo, Resolve, Revision,
    RevisionMeta, RevisionNumber, RevisionWrite, SamplerLease, Seq, SessionId, StateFilter,
    StoredResult, StreamItem, StreamRef, StreamState, SweepKind, Transition, WaitAnswer, WaitEntry,
    WrappedDek,
};
use ostrel_backend::{Backend, BackendError, Result, ShardIndex};
use ostrel_gateway_proto::canonical_descriptor_set::canonicalize;
use ostrel_gateway_proto::identifiers::{
    AttemptRef, CallId, ContractPackage, GroupName, OpId, RegId,
};
use ostrel_gateway_proto::ostrel::gateway::v1::BranchResult;
use ostrel_values::{DekId, NodeId, Ts};
use tokio::sync::Semaphore;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// How long a lease the fake's registrations hold, from its time.
const LEASE_MICROS: i64 = 30_000_000;

const CAPABILITIES: Capabilities = Capabilities {
    native_expiry: false,
    notifications: true,
    durable: false,
    multi_node: true,
    max_value_bytes: 16 * 1024 * 1024,
};

const SILENT_CAPABILITIES: Capabilities = Capabilities {
    notifications: false,
    ..CAPABILITIES
};

#[derive(Default)]
pub(crate) struct FakeBackend {
    state: Mutex<FakeState>,
    dropped_subscriptions: Arc<AtomicU32>,
    publishes_nothing: std::sync::atomic::AtomicBool,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum NextPutRevision {
    #[default]
    Applied,
    Refused,
    AnswerLost,
}

#[derive(Default)]
struct FakeState {
    seq: Seq,
    /// Every stored revision of each contract, oldest first.
    revisions: BTreeMap<ContractPackage, Vec<Revision>>,
    /// The last revision number of each contract, kept after deletion.
    last_numbers: BTreeMap<ContractPackage, RevisionNumber>,
    /// The sequence of each contract's last change, a write or a deletion.
    changed_at: BTreeMap<ContractPackage, Seq>,
    members: BTreeMap<OpId, Vec<RegistrationInfo>>,
    calls: BTreeMap<OpId, Vec<CallState>>,
    subscribers: Vec<UnboundedSender<Event>>,
    drop_notifications: bool,
    refuse_subscriptions: bool,
    unavailable_contracts_reads: u32,
    /// How many reads of `contracts` fail from the moment a revision has been written.
    unavailable_reads_after_a_write: u32,
    /// Revisions another node writes just before each of the next `put_revision` calls.
    interleaved_writes: Vec<RevisionWrite>,
    put_revision_calls: u32,
    next_put_revision: NextPutRevision,
    refuse_next_delete: bool,
    /// The most ops a deletion may name before `delete_contract` answers that it names too many.
    deletion_ops_budget: Option<usize>,
    /// How many of the next `delete_contract` calls find the contract deleted by another node just before.
    deletions_by_another_node: u32,
    calls_queries: Vec<(CallFilter, Page)>,
    failing_calls: u32,
    registrations_queries: Vec<(RegFilter, Page)>,
    contracts_calls: u32,
    revision_reads: u32,
    failing_revision_reads: u32,
    /// What a read of a revision waits for before it answers, which a test holds closed to deliver another
    /// event between the read and its answer.
    revision_gate: Option<Arc<Semaphore>>,
    /// What a subscription waits for before it is taken, which a test holds closed.
    subscription_gate: Option<Arc<Semaphore>>,
    subscribe_calls: u32,
}

impl FakeBackend {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Stores `write` as another node's push would, publishing its notification.
    pub(crate) fn store(&self, write: RevisionWrite) -> PutRevision {
        let mut state = self.state.lock().unwrap();
        let expect_seq = state.seq;
        state.put(write, expect_seq)
    }

    /// Writes `write` from another node just before the next `put_revision`; one write per call, in order.
    pub(crate) fn interleave_before_put(&self, write: RevisionWrite) {
        self.state.lock().unwrap().interleaved_writes.push(write);
    }

    /// The next `put_revision` fails as `NotExecuted` and writes nothing.
    pub(crate) fn refuse_next_put_revision(&self) {
        self.state.lock().unwrap().next_put_revision = NextPutRevision::Refused;
    }

    /// The next `put_revision` is applied and then answers `Ambiguous`, as a connection lost after the write
    /// does.
    pub(crate) fn lose_the_answer_of_the_next_put_revision(&self) {
        self.state.lock().unwrap().next_put_revision = NextPutRevision::AnswerLost;
    }

    /// Another node deletes the contract just before the next `delete_contract`, so that one finds it gone.
    pub(crate) fn delete_before_the_next_delete_contract(&self) {
        self.state.lock().unwrap().deletions_by_another_node += 1;
    }

    /// A `delete_contract` that names more than `budget` ops is refused as naming too many.
    pub(crate) fn bound_deletions_to(&self, budget: usize) {
        self.state.lock().unwrap().deletion_ops_budget = Some(budget);
    }

    /// The next `delete_contract` fails as `NotExecuted` and deletes nothing.
    pub(crate) fn refuse_next_delete_contract(&self) {
        self.state.lock().unwrap().refuse_next_delete = true;
    }

    pub(crate) fn delete(&self, package: &ContractPackage) {
        let mut state = self.state.lock().unwrap();
        let expect_seq = state.seq;
        state.delete(package, expect_seq);
    }

    /// A registration of the op whose lease ends after the fake's time, which is the Unix epoch.
    pub(crate) fn add_member(&self, op: &OpId, group: &str) {
        self.add_registration(op, group, Ts::try_from(LEASE_MICROS).unwrap());
    }

    /// A registration of the op whose lease has ended, which a listing of live registrations never returns.
    pub(crate) fn add_lapsed_member(&self, op: &OpId, group: &str) {
        self.add_registration(op, group, Ts::UNIX_EPOCH);
    }

    fn add_registration(&self, op: &OpId, group: &str, expires_at: Ts) {
        self.state
            .lock()
            .unwrap()
            .members
            .entry(op.clone())
            .or_default()
            .push(RegistrationInfo {
                registration: Registration {
                    reg_id: RegId::generate(),
                    client_id: "client".to_owned(),
                    session_id: SessionId::try_from("session".to_owned()).unwrap(),
                    node_id: NodeId::generate(),
                    group: group.parse::<GroupName>().unwrap(),
                    ops: vec![op.clone()],
                    capacity: 1,
                    labels: BTreeMap::new(),
                    lease_ttl: Duration::from_secs(30),
                    sdk: None,
                },
                advertised_credits: 1,
                expires_at,
            });
    }

    pub(crate) fn add_call(&self, op: &OpId, state: CallState) {
        self.state
            .lock()
            .unwrap()
            .calls
            .entry(op.clone())
            .or_default()
            .push(state);
    }

    pub(crate) fn drop_notifications(&self) {
        self.state.lock().unwrap().drop_notifications = true;
    }

    /// From now on the fake says it publishes no notifications, as a Backend configured without them does.
    pub(crate) fn publishing_nothing(&self) {
        self.publishes_nothing.store(true, Ordering::SeqCst);
    }

    /// `subscribe` fails, as with a Backend without notifications.
    pub(crate) fn refuse_subscriptions(&self) {
        self.state.lock().unwrap().refuse_subscriptions = true;
    }

    /// Publishes `ContractsChanged` at the current sequence again, as a late duplicate notification would.
    pub(crate) fn republish_latest_change(&self) {
        let mut state = self.state.lock().unwrap();
        let seq = state.seq;
        state
            .subscribers
            .retain(|subscriber| subscriber.send(Event::ContractsChanged { seq }).is_ok());
    }

    /// Ends every open subscription, as a lost Backend connection does.
    pub(crate) fn end_subscriptions(&self) {
        self.state.lock().unwrap().subscribers.clear();
    }

    /// Replaces the descriptor set of a stored revision with bytes that do not decode.
    pub(crate) fn corrupt(&self, package: &ContractPackage, revision: RevisionNumber) {
        let mut state = self.state.lock().unwrap();
        let stored = state
            .revisions
            .get_mut(package)
            .and_then(|revisions| {
                revisions
                    .iter_mut()
                    .find(|stored| stored.meta.revision == revision)
            })
            .expect("the fake corrupts only stored revisions");
        stored.descriptor_set = Bytes::from_static(b"garbage");
    }

    /// The Backend no longer holds the stored revision `revision` of `package`.
    pub(crate) fn forget(&self, package: &ContractPackage, revision: RevisionNumber) {
        if let Some(revisions) = self.state.lock().unwrap().revisions.get_mut(package) {
            revisions.retain(|stored| stored.meta.revision != revision);
        }
    }

    /// How many times a revision was read.
    pub(crate) fn revision_reads(&self) -> u32 {
        self.state.lock().unwrap().revision_reads
    }

    /// Makes every read of a revision answer only once the returned gate gets a permit, with what the Backend
    /// held when the read began.
    pub(crate) fn hold_revision_reads(&self) -> Arc<Semaphore> {
        let gate = Arc::new(Semaphore::new(0));
        self.state.lock().unwrap().revision_gate = Some(Arc::clone(&gate));
        gate
    }

    /// Makes every subscription take effect only once the returned gate gets a permit.
    pub(crate) fn hold_subscriptions(&self) -> Arc<Semaphore> {
        let gate = Arc::new(Semaphore::new(0));
        self.state.lock().unwrap().subscription_gate = Some(Arc::clone(&gate));
        gate
    }

    /// How many subscriptions were asked for, held or not.
    pub(crate) fn subscribe_calls(&self) -> u32 {
        self.state.lock().unwrap().subscribe_calls
    }

    /// The next `count` reads of a revision fail as a Backend outage would.
    pub(crate) fn fail_revision_reads(&self, count: u32) {
        self.state.lock().unwrap().failing_revision_reads = count;
    }

    /// The next `count` listings of calls fail as `NotExecuted`, as a shard out of reach does.
    pub(crate) fn fail_calls(&self, count: u32) {
        self.state.lock().unwrap().failing_calls = count;
    }

    /// The next `count` reads of `contracts` fail as a Backend outage would.
    pub(crate) fn fail_contracts_reads(&self, count: u32) {
        self.state.lock().unwrap().unavailable_contracts_reads = count;
    }

    /// The next `count` reads of `contracts` after the next write of a revision fail as a Backend outage would,
    /// while the write itself and every read before it succeed.
    pub(crate) fn fail_contracts_reads_after_the_next_write(&self, count: u32) {
        self.state.lock().unwrap().unavailable_reads_after_a_write = count;
    }

    /// How many subscriptions their subscriber has dropped.
    pub(crate) fn dropped_subscriptions(&self) -> u32 {
        self.dropped_subscriptions.load(Ordering::SeqCst)
    }

    pub(crate) fn seq(&self) -> Seq {
        self.state.lock().unwrap().seq
    }

    pub(crate) fn put_revision_calls(&self) -> u32 {
        self.state.lock().unwrap().put_revision_calls
    }

    /// Every `calls` listing asked for, in order.
    pub(crate) fn registrations_queries(&self) -> Vec<(RegFilter, Page)> {
        self.state.lock().unwrap().registrations_queries.clone()
    }

    pub(crate) fn calls_queries(&self) -> Vec<(CallFilter, Page)> {
        self.state.lock().unwrap().calls_queries.clone()
    }

    pub(crate) fn contracts_calls(&self) -> u32 {
        self.state.lock().unwrap().contracts_calls
    }

    /// Every stored revision of the contract, written fields and descriptor set included, oldest first.
    pub(crate) fn stored_revision_writes(&self, package: &ContractPackage) -> Vec<Revision> {
        self.state
            .lock()
            .unwrap()
            .revisions
            .get(package)
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn stored_revisions(&self, package: &ContractPackage) -> Vec<RevisionMeta> {
        self.state
            .lock()
            .unwrap()
            .revisions
            .get(package)
            .map_or_else(Vec::new, |revisions| {
                revisions
                    .iter()
                    .map(|revision| revision.meta.clone())
                    .collect()
            })
    }
}

/// A write of `descriptor_set`, canonicalised, as `pushed_by` would push it.
pub(crate) fn revision_write(package: &ContractPackage, descriptor_set: &[u8]) -> RevisionWrite {
    let canonical = canonicalize(descriptor_set).unwrap();
    RevisionWrite {
        package: package.clone(),
        content_hash: canonical.content_hash().clone(),
        descriptor_set: Bytes::from(canonical.into_bytes()),
        pushed_by: "another-node".to_owned(),
        forced: false,
        change_summary: String::new(),
    }
}

impl FakeState {
    fn put(&mut self, write: RevisionWrite, expect_seq: Seq) -> PutRevision {
        let latest = self
            .revisions
            .get(&write.package)
            .and_then(|revisions| revisions.last());
        if let Some(latest) = latest
            && latest.meta.content_hash == write.content_hash
        {
            return PutRevision::Unchanged {
                revision: latest.meta.revision,
            };
        }
        if expect_seq != self.seq {
            return PutRevision::SeqMismatch { current: self.seq };
        }
        let revision = self
            .last_numbers
            .get(&write.package)
            .map_or(RevisionNumber::FIRST, |last| last.next().unwrap());
        let seq = self.seq.next().unwrap();
        self.seq = seq;
        self.last_numbers.insert(write.package.clone(), revision);
        self.changed_at.insert(write.package.clone(), seq);
        self.revisions
            .entry(write.package.clone())
            .or_default()
            .push(Revision {
                meta: RevisionMeta {
                    package: write.package,
                    revision,
                    content_hash: write.content_hash,
                    pushed_by: write.pushed_by,
                    pushed_at: Ts::UNIX_EPOCH,
                    forced: write.forced,
                    change_summary: write.change_summary,
                },
                descriptor_set: write.descriptor_set,
            });
        self.publish(seq);
        PutRevision::Written { seq, revision }
    }

    /// The ops of `ops` that are in use, when a deletion of `package` at `expect_seq` would be written: a contract
    /// that is gone or a sequence that moved is decided first, as the Backend does.
    fn ops_in_use(
        &self,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> BTreeSet<OpId> {
        if expect_seq != self.seq || !self.revisions.contains_key(package) {
            return BTreeSet::new();
        }
        ops.iter()
            .filter(|op| {
                self.members
                    .get(*op)
                    .is_some_and(|groups| !groups.is_empty())
                    || self.calls.get(*op).is_some_and(|calls| {
                        calls
                            .iter()
                            .any(|state| StateFilter::NonTerminal.matches(*state))
                    })
            })
            .cloned()
            .collect()
    }

    fn delete(&mut self, package: &ContractPackage, expect_seq: Seq) -> PutRevision {
        let Some(revisions) = self.revisions.remove(package) else {
            let revision = *self
                .last_numbers
                .get(package)
                .expect("the fake deletes only contracts it stored");
            return PutRevision::Unchanged { revision };
        };
        if expect_seq != self.seq {
            self.revisions.insert(package.clone(), revisions);
            return PutRevision::SeqMismatch { current: self.seq };
        }
        let seq = self.seq.next().unwrap();
        self.seq = seq;
        self.changed_at.insert(package.clone(), seq);
        self.publish(seq);
        PutRevision::Written {
            seq,
            revision: revisions.last().unwrap().meta.revision,
        }
    }

    fn publish(&mut self, seq: Seq) {
        if self.drop_notifications {
            return;
        }
        self.subscribers
            .retain(|subscriber| subscriber.send(Event::ContractsChanged { seq }).is_ok());
    }

    fn changes(&self, since: Seq) -> ContractChanges {
        let since = if since > self.seq { Seq::ZERO } else { since };
        let mut changed: Vec<(&ContractPackage, &Seq)> = self
            .changed_at
            .iter()
            .filter(|(_, changed_at)| **changed_at > since)
            .collect();
        changed.sort_by_key(|(_, changed_at)| **changed_at);
        ContractChanges {
            seq: self.seq,
            changes: changed
                .into_iter()
                .map(|(package, _)| {
                    self.revisions.get(package).map_or_else(
                        || ContractChange::Deleted(package.clone()),
                        |revisions| ContractChange::Latest(revisions.last().unwrap().clone()),
                    )
                })
                .collect(),
        }
    }
}

struct Notifications {
    events: UnboundedReceiver<Event>,
    dropped: Arc<AtomicU32>,
}

impl Drop for Notifications {
    fn drop(&mut self) {
        self.dropped.fetch_add(1, Ordering::SeqCst);
    }
}

impl Stream for Notifications {
    type Item = Event;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        self.events.poll_recv(cx)
    }
}

fn refused<T>(method: &str) -> Result<T> {
    Err(BackendError::Invalid {
        detail: format!("the registry's fake Backend does not implement {method}"),
    })
}

#[async_trait::async_trait]
impl Backend for FakeBackend {
    fn capabilities(&self) -> &Capabilities {
        if self.publishes_nothing.load(Ordering::SeqCst) {
            &SILENT_CAPABILITIES
        } else {
            &CAPABILITIES
        }
    }

    async fn now(&self) -> Result<Ts> {
        Ok(Ts::UNIX_EPOCH)
    }

    async fn layout_version(&self) -> Result<Option<u32>> {
        refused("layout_version")
    }

    async fn migrate(&self, _to: u32) -> Result<()> {
        refused("migrate")
    }

    async fn put_revision(&self, w: RevisionWrite, expect_seq: Seq) -> Result<PutRevision> {
        let mut state = self.state.lock().unwrap();
        state.put_revision_calls += 1;
        let fate = std::mem::take(&mut state.next_put_revision);
        if fate == NextPutRevision::Refused {
            return Err(BackendError::NotExecuted {
                source: "the fake Backend refuses the write".into(),
            });
        }
        if !state.interleaved_writes.is_empty() {
            let interleaved = state.interleaved_writes.remove(0);
            let current = state.seq;
            state.put(interleaved, current);
        }
        let put = state.put(w, expect_seq);
        if matches!(put, PutRevision::Written { .. }) {
            state.unavailable_contracts_reads = state.unavailable_reads_after_a_write;
            state.unavailable_reads_after_a_write = 0;
        }
        if fate == NextPutRevision::AnswerLost {
            return Err(BackendError::Ambiguous {
                source: "the fake Backend lost the answer of the write".into(),
            });
        }
        Ok(put)
    }

    async fn delete_contract(
        &self,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        let mut state = self.state.lock().unwrap();
        if std::mem::take(&mut state.refuse_next_delete) {
            return Err(BackendError::NotExecuted {
                source: "the fake Backend refuses the deletion".into(),
            });
        }
        if let Some(budget) = state
            .deletion_ops_budget
            .filter(|budget| ops.len() > *budget)
        {
            return Ok(ContractDeletion::TooManyOps {
                ops: ops.len(),
                budget,
            });
        }
        if !state.interleaved_writes.is_empty() {
            let interleaved = state.interleaved_writes.remove(0);
            let current = state.seq;
            state.put(interleaved, current);
        }
        if state.deletions_by_another_node > 0 {
            state.deletions_by_another_node -= 1;
            let current = state.seq;
            state.delete(package, current);
        }
        let in_use = state.ops_in_use(package, expect_seq, ops);
        if !in_use.is_empty() {
            return Ok(ContractDeletion::InUse { ops: in_use });
        }
        let deleted = state.delete(package, expect_seq);
        if matches!(deleted, PutRevision::Written { .. }) {
            state.unavailable_contracts_reads = state.unavailable_reads_after_a_write;
            state.unavailable_reads_after_a_write = 0;
        }
        Ok(ContractDeletion::Decided(deleted))
    }

    async fn contracts(&self, since: Seq) -> Result<ContractChanges> {
        let mut state = self.state.lock().unwrap();
        state.contracts_calls += 1;
        if state.unavailable_contracts_reads > 0 {
            state.unavailable_contracts_reads -= 1;
            return Err(BackendError::NotExecuted {
                source: "the fake Backend is unavailable".into(),
            });
        }
        Ok(state.changes(since))
    }

    async fn revision(
        &self,
        package: &ContractPackage,
        rev: RevisionNumber,
    ) -> Result<Option<Revision>> {
        let (read, gate) = {
            let mut state = self.state.lock().unwrap();
            state.revision_reads += 1;
            if state.failing_revision_reads > 0 {
                state.failing_revision_reads -= 1;
                return Err(BackendError::NotExecuted {
                    source: "the fake Backend is unavailable".into(),
                });
            }
            let read = state.revisions.get(package).and_then(|revisions| {
                revisions
                    .iter()
                    .find(|revision| revision.meta.revision == rev)
                    .cloned()
            });
            (read, state.revision_gate.clone())
        };
        if let Some(gate) = gate {
            gate.acquire().await.expect("the gate stays open").forget();
        }
        Ok(read)
    }

    async fn revisions(&self, package: &ContractPackage) -> Result<Vec<RevisionMeta>> {
        Ok(self.stored_revisions(package))
    }

    async fn node_heartbeat(&self, _node: &NodeInfo, _ttl: Duration) -> Result<()> {
        refused("node_heartbeat")
    }

    async fn node_leave(&self, _node_id: &NodeId) -> Result<()> {
        refused("node_leave")
    }

    async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        refused("nodes")
    }

    async fn acquire_sampler(&self, _node: &NodeId, _ttl: Duration) -> Result<SamplerLease> {
        refused("acquire_sampler")
    }

    async fn release_sampler(&self, _node: &NodeId) -> Result<()> {
        refused("release_sampler")
    }

    async fn cluster_counts(&self) -> Result<ClusterCounts> {
        refused("cluster_counts")
    }

    async fn register(&self, _r: Registration) -> Result<RegId> {
        refused("register")
    }

    async fn renew(&self, _session: &SessionId, _regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        refused("renew")
    }

    async fn deregister(&self, _reg_id: &RegId) -> Result<Deregistration> {
        refused("deregister")
    }

    async fn members(&self, _op: &OpId, _asker: &NodeId) -> Result<Vec<GroupInfo>> {
        refused("members")
    }

    async fn registrations(&self, f: RegFilter, page: Page) -> Result<Paged<RegistrationInfo>> {
        let mut state = self.state.lock().unwrap();
        state.registrations_queries.push((f.clone(), page.clone()));
        let live: Vec<RegistrationInfo> =
            f.op.and_then(|op| state.members.get(&op))
                .into_iter()
                .flatten()
                .filter(|info| info.expires_at > Ts::UNIX_EPOCH)
                .cloned()
                .collect();
        let wanted = usize::try_from(page.limit.get()).unwrap();
        let next = (live.len() > wanted)
            .then(|| live.get(wanted - 1))
            .flatten()
            .map(|last| Cursor::try_from(last.registration.reg_id.to_string().as_str()).unwrap());
        let items = live.into_iter().take(wanted).collect();
        Ok(Paged { items, next })
    }

    async fn admit(&self, _c: NewCall) -> Result<Admission> {
        refused("admit")
    }

    async fn wait(&self, _entries: &[WaitEntry]) -> Result<Vec<WaitAnswer>> {
        refused("wait")
    }

    async fn dispatch(&self, _call: &CallId, _d: DispatchSpec) -> Result<Transition> {
        refused("dispatch")
    }

    async fn dispatch_and_claim(
        &self,
        _call: &CallId,
        _d: DispatchSpec,
        _claim: LocalClaim,
    ) -> Result<DispatchedClaim> {
        refused("dispatch_and_claim")
    }

    async fn claim_invocations(&self, _c: ClaimRequest) -> Result<Claimed> {
        refused("claim_invocations")
    }

    async fn complete(
        &self,
        _a: &AttemptRef,
        _r: AttemptResult,
        _next: Next,
    ) -> Result<Completion> {
        refused("complete")
    }

    async fn resolve(&self, _r: Resolve) -> Result<Transition> {
        refused("resolve")
    }

    async fn progress(&self, _p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        refused("progress")
    }

    async fn cancel(&self, _s: CallSelector, _c: CancelRequest) -> Result<CancelResult> {
        refused("cancel")
    }

    async fn call(&self, _id: &CallId) -> Result<Option<CallRecord>> {
        refused("call")
    }

    async fn call_status(&self, _id: &CallId) -> Result<Option<CallStatus>> {
        refused("call_status")
    }

    /// A display listing that skipped a shard and shows nothing of the calls it holds: a reader that takes it for
    /// the listing it must act on misses every call the fake holds.
    async fn calls_shown(&self, _f: CallFilter, _page: Page) -> Result<CallsShown> {
        Ok(CallsShown::Partial {
            shown: Paged {
                items: Vec::new(),
                next: None,
            },
            unanswered: vec![ShardIndex::new(1)],
        })
    }

    async fn calls(&self, f: CallFilter, page: Page) -> Result<Paged<CallSummary>> {
        let mut state = self.state.lock().unwrap();
        if state.failing_calls > 0 {
            state.failing_calls -= 1;
            return Err(BackendError::NotExecuted {
                source: "a shard did not answer".into(),
            });
        }
        state.calls_queries.push((f.clone(), page.clone()));
        let op = f.op.expect("the registry lists calls of one op");
        let items: Vec<CallSummary> = state
            .calls
            .get(&op)
            .into_iter()
            .flatten()
            .filter(|call_state| f.state.is_none_or(|wanted| wanted.matches(**call_state)))
            .take(usize::try_from(page.limit.get()).unwrap())
            .map(|call_state| CallSummary {
                call_id: "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".parse().unwrap(),
                op: op.clone(),
                state: *call_state,
                tenant: String::new(),
                scope: String::new(),
                client_id: String::new(),
                admitted_at: Ts::UNIX_EPOCH,
                deadline: Ts::UNIX_EPOCH,
                outcome: None,
            })
            .collect();
        Ok(Paged { items, next: None })
    }

    async fn result(&self, _id: &CallId) -> Result<Option<StoredResult>> {
        refused("result")
    }

    async fn branch_results(
        &self,
        _id: &CallId,
        _excluded: &BTreeSet<String>,
    ) -> Result<Option<Vec<BranchResult>>> {
        refused("branch_results")
    }

    async fn dedup_record(
        &self,
        _op: &OpId,
        _scope: &str,
        _key: &str,
    ) -> Result<Option<DedupRecord>> {
        refused("dedup_record")
    }

    async fn grant(&self, _s: &StreamRef, _granted_seq: u64, _granted_bytes: u64) -> Result<()> {
        refused("grant")
    }

    async fn stream_state(&self, _s: &StreamRef) -> Result<StreamState> {
        refused("stream_state")
    }

    async fn append(&self, _s: &StreamRef, _item: StreamItem) -> Result<AppendResult> {
        refused("append")
    }

    async fn streaming_calls_of(&self, _node_id: &NodeId) -> Result<Vec<CallId>> {
        refused("streaming_calls_of")
    }

    async fn read(&self, _s: &StreamRef, _from_seq: u64, _max: u32) -> Result<Vec<StreamItem>> {
        refused("read")
    }

    async fn claim_expired(
        &self,
        _claim_id: ClaimId,
        _kind: ExpiryKind,
        _batch: u32,
        _claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        refused("claim_expired")
    }

    async fn release_expired(&self, _kind: ExpiryKind, _claim_id: &ClaimId) -> Result<()> {
        refused("release_expired")
    }

    async fn ack_expired(
        &self,
        _kind: ExpiryKind,
        _claim_id: &ClaimId,
        _ids: &[ExpiryId],
    ) -> Result<()> {
        refused("ack_expired")
    }

    async fn sweep(&self, _kind: SweepKind, _batch: u32) -> Result<u64> {
        refused("sweep")
    }

    async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream> {
        assert_eq!(
            channels,
            [Channel::Contracts],
            "the registry subscribes to contracts only"
        );
        let gate = {
            let mut state = self.state.lock().unwrap();
            state.subscribe_calls += 1;
            state.subscription_gate.clone()
        };
        if let Some(gate) = gate {
            gate.acquire().await.expect("the gate stays open").forget();
        }
        let mut state = self.state.lock().unwrap();
        if state.refuse_subscriptions {
            return refused("subscribe");
        }
        let (sender, receiver) = unbounded_channel();
        state.subscribers.push(sender);
        Ok(Box::pin(Notifications {
            events: receiver,
            dropped: Arc::clone(&self.dropped_subscriptions),
        }))
    }

    async fn unsubscribe(&self, _channels: &[Channel]) -> Result<()> {
        refused("unsubscribe")
    }

    async fn notify(&self, _channel: Channel, _event: Event) -> Result<()> {
        refused("notify")
    }

    async fn put_dek(&self, _dek: WrappedDek) -> Result<()> {
        refused("put_dek")
    }

    async fn dek(&self, _id: &DekId) -> Result<Option<WrappedDek>> {
        refused("dek")
    }

    async fn append_audit(&self, _e: AuditEvent) -> Result<()> {
        refused("append_audit")
    }

    async fn audit(&self, _f: AuditFilter, _page: Page) -> Result<Paged<AuditEvent>> {
        refused("audit")
    }
}

#[cfg(test)]
#[path = "test_backend_test.rs"]
mod test_backend_test;
