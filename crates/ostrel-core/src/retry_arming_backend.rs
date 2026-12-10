//! The Backend of a node as its retry timers see it: every method call goes to the Backend it wraps, and the
//! transitions that scheduled a retry, which the Backend applied, arm the timer of that retry.

use std::collections::BTreeSet;
use std::time::Duration;

use ostrel_backend::types::{
    Admission, AppendResult, AttemptProgress, AttemptResult, AttemptState, AuditEvent, AuditFilter,
    CallFilter, CallRecord, CallSelector, CallSummary, CancelRequest, CancelResult, Capabilities,
    Channel, ClaimId, ClaimRequest, Claimed, Completion, ContractChanges, DedupRecord,
    DispatchSpec, Event, EventStream, Expired, ExpiryId, ExpiryKind, GroupInfo, LeaseState,
    NewCall, Next, NodeInfo, Page, Paged, PutRevision, RegFilter, RegRenewal, Registration,
    RegistrationInfo, Resolve, Revision, RevisionMeta, RevisionNumber, RevisionWrite, Seq,
    SessionId, StoredResult, StreamItem, StreamRef, StreamState, SweepKind, Transition, WrappedDek,
};
use ostrel_backend::{Backend, Result};
use ostrel_proto::identifiers::{
    AttemptRef, CallId, ContractPackage, DekId, NodeId, OpId, RegId, Ts,
};
use ostrel_proto::ostrel::gateway::v1::BranchResult;

use crate::dispatch::retry_timers::RetryTimers;

/// A Backend that hands the retries its transitions scheduled to `timers`.
pub struct RetryArmingBackend {
    inner: &'static dyn Backend,
    timers: RetryTimers,
}

impl RetryArmingBackend {
    pub fn new(inner: &'static dyn Backend, timers: RetryTimers) -> Self {
        Self { inner, timers }
    }
}

#[async_trait::async_trait]
impl Backend for RetryArmingBackend {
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
    ) -> Result<PutRevision> {
        self.inner.delete_contract(package, expect_seq).await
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

    async fn register(&self, r: Registration) -> Result<RegId> {
        self.inner.register(r).await
    }

    async fn renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        self.inner.renew(session, regs).await
    }

    async fn deregister(&self, reg_id: &RegId) -> Result<()> {
        self.inner.deregister(reg_id).await
    }

    async fn members(&self, op: &OpId) -> Result<Vec<GroupInfo>> {
        self.inner.members(op).await
    }

    async fn registrations(&self, f: RegFilter, page: Page) -> Result<Paged<RegistrationInfo>> {
        self.inner.registrations(f, page).await
    }

    async fn admit(&self, c: NewCall) -> Result<Admission> {
        self.inner.admit(c).await
    }

    async fn wait(&self, call: &CallId, until: Ts, recheck_at: Option<Ts>) -> Result<Transition> {
        self.inner.wait(call, until, recheck_at).await
    }

    async fn dispatch(&self, call: &CallId, d: DispatchSpec) -> Result<Transition> {
        self.inner.dispatch(call, d).await
    }

    async fn claim_invocations(&self, c: ClaimRequest) -> Result<Claimed> {
        self.inner.claim_invocations(c).await
    }

    async fn complete(&self, a: &AttemptRef, r: AttemptResult, next: Next) -> Result<Completion> {
        let completion = self.inner.complete(a, r, next.clone()).await?;
        self.timers.after_completion(a, &next, &completion);
        Ok(completion)
    }

    async fn resolve(&self, r: Resolve) -> Result<Transition> {
        let transition = self.inner.resolve(r.clone()).await?;
        self.timers.after_resolve(&r, &transition);
        Ok(transition)
    }

    async fn progress(&self, p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        self.inner.progress(p).await
    }

    async fn cancel(&self, s: CallSelector, c: CancelRequest) -> Result<CancelResult> {
        self.inner.cancel(s, c).await
    }

    async fn call(&self, id: &CallId) -> Result<Option<CallRecord>> {
        self.inner.call(id).await
    }

    async fn calls(&self, f: CallFilter, page: Page) -> Result<Paged<CallSummary>> {
        self.inner.calls(f, page).await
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

    async fn ack_expired(&self, kind: ExpiryKind, ids: &[ExpiryId]) -> Result<()> {
        self.inner.ack_expired(kind, ids).await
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

#[cfg(test)]
#[path = "retry_arming_backend_test.rs"]
mod retry_arming_backend_test;
