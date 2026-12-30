//! A Backend that records what the node of a test passes it, and forwards every method to the Backend it wraps.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ostrel_backend::types::{
    Admission, AppendResult, AttemptProgress, AttemptResult, AttemptState, AuditEvent, AuditFilter,
    CallFilter, CallRecord, CallSelector, CallStatus, CallSummary, CallsShown, CancelRequest,
    CancelResult, Capabilities, Channel, ClaimId, ClaimRequest, Claimed, ClusterCounts, Completion,
    ContractChanges, ContractDeletion, DedupRecord, Deregistration, DispatchSpec, DispatchedClaim,
    Event, EventStream, Expired, ExpiryId, ExpiryKind, GroupInfo, LeaseState, LocalClaim, NewCall,
    Next, NodeInfo, Page, Paged, PutRevision, RegFilter, RegRenewal, Registration,
    RegistrationInfo, ReportId, Resolve, Revision, RevisionMeta, RevisionNumber, RevisionWrite,
    SamplerLease, Seq, SessionId, SpanId, StoredResult, StreamItem, StreamRef, StreamState,
    SweepKind, Target, Transition, WaitAnswer, WaitEntry, WrappedDek,
};
use ostrel_backend::{Backend, Result};
use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, ContractPackage, OpId, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::BranchResult;
use ostrel_values::{DekId, NodeId, Ts};

/// The record behind `lock`, whether or not a test that failed held it.
fn recorded<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the node passed the Backend, in order.
#[derive(Default)]
pub(crate) struct Tap {
    changed: tokio::sync::Notify,
    pub(crate) admitted: Mutex<Vec<SpanId>>,
    pub(crate) dispatched: Mutex<Vec<Target>>,
    /// The dispatches the Backend has made, noted once it has made them, unlike `dispatched`, which notes what
    /// the node passed it.
    pub(crate) dispatches_made: Mutex<Vec<Target>>,
    /// The calls the Backend has answered a wait for, noted once it has: each time a call is made to wait or
    /// its wait is moved.
    pub(crate) waits_made: Mutex<Vec<CallId>>,
    pub(crate) completed: Mutex<Vec<(AttemptRef, Next)>>,
    pub(crate) resolved: Mutex<Vec<Resolve>>,
    pub(crate) reports: Mutex<Vec<ReportId>>,
    /// Each ask for the sampler lease, with who asked and what the Backend answered, noted once it has.
    pub(crate) sampler_asked: Mutex<Vec<(NodeId, SamplerLease)>>,
    /// Who gave the sampler lease up, noted whether or not the release reached the Backend.
    pub(crate) sampler_released: Mutex<Vec<NodeId>>,
    /// Whether a release of the sampler lease is told done and kept from the Backend, which is what a node that
    /// was killed leaves: a lease nobody gave up.
    pub(crate) keeps_released_samplers: AtomicBool,
    /// While set, an admission waits after it was noted until the gate is opened.
    admission_gate: Mutex<Option<tokio::sync::watch::Sender<bool>>>,
}

impl Tap {
    /// From now on every admission the node passes the Backend waits, after it is noted, until the returned
    /// gate is opened.
    pub(crate) fn hold_admissions(&self) -> tokio::sync::watch::Sender<bool> {
        let (gate, _closed) = tokio::sync::watch::channel(false);
        *recorded(&self.admission_gate) = Some(gate.clone());
        gate
    }

    /// Waits until `seen` holds of what the node has passed so far, and answers what it was shown. It looks again
    /// after every call the node makes, and never on a timer.
    pub(crate) async fn until<T>(&self, mut seen: impl FnMut(&Self) -> Option<T>) -> T {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if let Some(found) = seen(self) {
                return found;
            }
            changed.await;
        }
    }
}

pub(crate) struct TappedBackend {
    inner: Arc<dyn Backend>,
    tap: Arc<Tap>,
}

impl TappedBackend {
    pub(crate) fn around(inner: Box<dyn Backend>, tap: Arc<Tap>) -> Self {
        Self::sharing(Arc::from(inner), tap)
    }

    /// A tap of `inner`, which other nodes may hold as well: each node's tap sees only what that node passes.
    pub(crate) fn sharing(inner: Arc<dyn Backend>, tap: Arc<Tap>) -> Self {
        Self { inner, tap }
    }
}

#[async_trait::async_trait]
impl Backend for TappedBackend {
    fn capabilities(&self) -> &Capabilities {
        self.inner.capabilities()
    }

    async fn now(&self) -> Result<Ts> {
        self.inner.now().await
    }

    async fn layout_version(&self) -> Result<Option<u32>> {
        self.inner.layout_version().await
    }

    async fn migrate(&self, to: u32) -> Result<()> {
        self.inner.migrate(to).await
    }

    async fn put_revision(&self, w: RevisionWrite, expect_seq: Seq) -> Result<PutRevision> {
        self.inner.put_revision(w, expect_seq).await
    }

    async fn delete_contract(
        &self,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        self.inner.delete_contract(package, expect_seq, ops).await
    }

    async fn contracts(&self, since: Seq) -> Result<ContractChanges> {
        self.inner.contracts(since).await
    }

    async fn revision(
        &self,
        package: &ContractPackage,
        rev: RevisionNumber,
    ) -> Result<Option<Revision>> {
        self.inner.revision(package, rev).await
    }

    async fn revisions(&self, package: &ContractPackage) -> Result<Vec<RevisionMeta>> {
        self.inner.revisions(package).await
    }

    async fn node_heartbeat(&self, node: &NodeInfo, ttl: Duration) -> Result<()> {
        self.inner.node_heartbeat(node, ttl).await
    }

    async fn node_leave(&self, node_id: &NodeId) -> Result<()> {
        self.inner.node_leave(node_id).await
    }

    async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        self.inner.nodes().await
    }

    async fn acquire_sampler(&self, node: &NodeId, ttl: Duration) -> Result<SamplerLease> {
        let lease = self.inner.acquire_sampler(node, ttl).await?;
        recorded(&self.tap.sampler_asked).push((*node, lease));
        self.tap.changed.notify_waiters();
        Ok(lease)
    }

    async fn release_sampler(&self, node: &NodeId) -> Result<()> {
        recorded(&self.tap.sampler_released).push(*node);
        self.tap.changed.notify_waiters();
        if self.tap.keeps_released_samplers.load(Ordering::SeqCst) {
            return Ok(());
        }
        self.inner.release_sampler(node).await
    }

    async fn cluster_counts(&self) -> Result<ClusterCounts> {
        self.inner.cluster_counts().await
    }

    async fn register(&self, r: Registration) -> Result<RegId> {
        self.inner.register(r).await
    }

    async fn renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        self.inner.renew(session, regs).await
    }

    async fn deregister(&self, reg_id: &RegId) -> Result<Deregistration> {
        self.inner.deregister(reg_id).await
    }

    async fn members(&self, op: &OpId, asker: &NodeId) -> Result<Vec<GroupInfo>> {
        self.inner.members(op, asker).await
    }

    async fn registrations(&self, f: RegFilter, page: Page) -> Result<Paged<RegistrationInfo>> {
        self.inner.registrations(f, page).await
    }

    async fn admit(&self, c: NewCall) -> Result<Admission> {
        recorded(&self.tap.admitted).push(c.span_id);
        self.tap.changed.notify_waiters();
        let gate = recorded(&self.tap.admission_gate)
            .as_ref()
            .map(tokio::sync::watch::Sender::subscribe);
        if let Some(mut gate) = gate {
            let _opened = gate.wait_for(|open| *open).await;
        }
        self.inner.admit(c).await
    }

    async fn wait(&self, entries: &[WaitEntry]) -> Result<Vec<WaitAnswer>> {
        let answers = self.inner.wait(entries).await?;
        recorded(&self.tap.waits_made).extend(entries.iter().map(|entry| entry.call));
        self.tap.changed.notify_waiters();
        Ok(answers)
    }

    async fn dispatch(&self, call: &CallId, d: DispatchSpec) -> Result<Transition> {
        let target = d.target.clone();
        recorded(&self.tap.dispatched).push(target.clone());
        self.tap.changed.notify_waiters();
        let transition = self.inner.dispatch(call, d).await?;
        recorded(&self.tap.dispatches_made).push(target);
        self.tap.changed.notify_waiters();
        Ok(transition)
    }

    async fn dispatch_and_claim(
        &self,
        call: &CallId,
        d: DispatchSpec,
        claim: LocalClaim,
    ) -> Result<DispatchedClaim> {
        let target = d.target.clone();
        recorded(&self.tap.dispatched).push(target.clone());
        self.tap.changed.notify_waiters();
        let outcome = self.inner.dispatch_and_claim(call, d, claim).await?;
        recorded(&self.tap.dispatches_made).push(target);
        self.tap.changed.notify_waiters();
        Ok(outcome)
    }

    async fn claim_invocations(&self, c: ClaimRequest) -> Result<Claimed> {
        self.inner.claim_invocations(c).await
    }

    async fn complete(&self, a: &AttemptRef, r: AttemptResult, next: Next) -> Result<Completion> {
        recorded(&self.tap.completed).push((a.clone(), next.clone()));
        self.tap.changed.notify_waiters();
        self.inner.complete(a, r, next).await
    }

    async fn resolve(&self, r: Resolve) -> Result<Transition> {
        recorded(&self.tap.resolved).push(r.clone());
        self.tap.changed.notify_waiters();
        self.inner.resolve(r).await
    }

    async fn progress(&self, p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        recorded(&self.tap.reports).extend(
            p.iter()
                .filter_map(|entry| entry.progress.as_ref().map(|report| report.id)),
        );
        self.tap.changed.notify_waiters();
        self.inner.progress(p).await
    }

    async fn cancel(&self, s: CallSelector, c: CancelRequest) -> Result<CancelResult> {
        self.inner.cancel(s, c).await
    }

    async fn call(&self, id: &CallId) -> Result<Option<CallRecord>> {
        self.inner.call(id).await
    }

    async fn call_status(&self, id: &CallId) -> Result<Option<CallStatus>> {
        self.inner.call_status(id).await
    }

    async fn calls(&self, f: CallFilter, page: Page) -> Result<Paged<CallSummary>> {
        self.inner.calls(f, page).await
    }

    async fn calls_shown(&self, f: CallFilter, page: Page) -> Result<CallsShown> {
        self.inner.calls_shown(f, page).await
    }

    async fn result(&self, id: &CallId) -> Result<Option<StoredResult>> {
        self.inner.result(id).await
    }

    async fn branch_results(
        &self,
        id: &CallId,
        excluded: &BTreeSet<String>,
    ) -> Result<Option<Vec<BranchResult>>> {
        self.inner.branch_results(id, excluded).await
    }

    async fn dedup_record(&self, op: &OpId, scope: &str, key: &str) -> Result<Option<DedupRecord>> {
        self.inner.dedup_record(op, scope, key).await
    }

    async fn grant(&self, s: &StreamRef, granted_seq: u64, granted_bytes: u64) -> Result<()> {
        self.inner.grant(s, granted_seq, granted_bytes).await
    }

    async fn stream_state(&self, s: &StreamRef) -> Result<StreamState> {
        self.inner.stream_state(s).await
    }

    async fn append(&self, s: &StreamRef, item: StreamItem) -> Result<AppendResult> {
        self.inner.append(s, item).await
    }

    async fn streaming_calls_of(&self, node_id: &NodeId) -> Result<Vec<CallId>> {
        self.inner.streaming_calls_of(node_id).await
    }

    async fn read(&self, s: &StreamRef, from_seq: u64, max: u32) -> Result<Vec<StreamItem>> {
        self.inner.read(s, from_seq, max).await
    }

    async fn claim_expired(
        &self,
        claim_id: ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        self.inner
            .claim_expired(claim_id, kind, batch, claim_ttl)
            .await
    }

    async fn release_expired(&self, kind: ExpiryKind, claim_id: &ClaimId) -> Result<()> {
        self.inner.release_expired(kind, claim_id).await
    }

    async fn ack_expired(
        &self,
        kind: ExpiryKind,
        claim_id: &ClaimId,
        ids: &[ExpiryId],
    ) -> Result<()> {
        self.inner.ack_expired(kind, claim_id, ids).await
    }

    async fn sweep(&self, kind: SweepKind, batch: u32) -> Result<u64> {
        self.inner.sweep(kind, batch).await
    }

    async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream> {
        self.inner.subscribe(channels).await
    }

    async fn unsubscribe(&self, channels: &[Channel]) -> Result<()> {
        self.inner.unsubscribe(channels).await
    }

    async fn notify(&self, channel: Channel, event: Event) -> Result<()> {
        self.inner.notify(channel, event).await
    }

    async fn put_dek(&self, dek: WrappedDek) -> Result<()> {
        self.inner.put_dek(dek).await
    }

    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>> {
        self.inner.dek(id).await
    }

    async fn append_audit(&self, e: AuditEvent) -> Result<()> {
        self.inner.append_audit(e).await
    }

    async fn audit(&self, f: AuditFilter, page: Page) -> Result<Paged<AuditEvent>> {
        self.inner.audit(f, page).await
    }
}
