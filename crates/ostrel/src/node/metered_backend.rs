//! The Backend of a node as the node's metrics see it: every method call is timed and counted by method and
//! by the kind of its failure, and the transitions that end an attempt or a call are measured once they
//! applied.

use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::types::{
    Admission, AppendResult, AttemptProgress, AttemptResult, AttemptState, AuditEvent, AuditFilter,
    CallFilter, CallRecord, CallSelector, CallSummary, CancelRequest, CancelResult, Capabilities,
    Channel, ClaimRequest, Completion, ContractChanges, DedupRecord, DispatchSpec, Event,
    EventStream, Expired, ExpiryId, ExpiryKind, GroupInfo, Invocation, LeaseState, NewCall, Next,
    NodeInfo, Page, Paged, PutRevision, RegFilter, RegRenewal, Registration, RegistrationInfo,
    Resolve, ResolveTarget, Revision, RevisionMeta, RevisionNumber, RevisionWrite, Seq, SessionId,
    StoredResult, StreamItem, StreamRef, StreamState, SweepKind, Transition, WrappedDek,
};
use ostrel_backend::{Backend, BackendError, Result};
use ostrel_core::metrics::Metrics;
use ostrel_core::node_clock::NodeClock;
use ostrel_core::observation::measure_end;
use ostrel_proto::identifiers::{
    AttemptRef, CallId, ContractPackage, DekId, NodeId, OpId, RegId, Ts,
};
use tokio::time::Instant;

/// A Backend that measures what passes through it.
pub struct MeteredBackend {
    inner: &'static dyn Backend,
    clock: &'static NodeClock,
    metrics: Arc<Metrics>,
}

impl MeteredBackend {
    /// `clock` dates the end of a call, in Backend time.
    pub fn new(
        inner: &'static dyn Backend,
        clock: &'static NodeClock,
        metrics: Arc<Metrics>,
    ) -> Self {
        Self {
            inner,
            clock,
            metrics,
        }
    }
}

#[async_trait::async_trait]
impl Backend for MeteredBackend {
    fn capabilities(&self) -> &Capabilities {
        unimplemented!()
    }

    async fn now(&self) -> Result<Ts> {
        unimplemented!()
    }

    async fn layout_version(&self) -> Result<Option<u32>> {
        unimplemented!()
    }

    async fn migrate(&self, to: u32) -> Result<()> {
        unimplemented!()
    }

    async fn put_revision(&self, w: RevisionWrite, expect_seq: Seq) -> Result<PutRevision> {
        unimplemented!()
    }

    async fn delete_contract(
        &self,
        package: &ContractPackage,
        expect_seq: Seq,
    ) -> Result<PutRevision> {
        unimplemented!()
    }

    async fn contracts(&self, since: Seq) -> Result<ContractChanges> {
        unimplemented!()
    }

    async fn revision(
        &self,
        package: &ContractPackage,
        rev: RevisionNumber,
    ) -> Result<Option<Revision>> {
        unimplemented!()
    }

    async fn revisions(&self, package: &ContractPackage) -> Result<Vec<RevisionMeta>> {
        unimplemented!()
    }

    async fn node_heartbeat(&self, node: &NodeInfo, ttl: Duration) -> Result<()> {
        unimplemented!()
    }

    async fn node_leave(&self, node_id: &NodeId) -> Result<()> {
        unimplemented!()
    }

    async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        unimplemented!()
    }

    async fn register(&self, r: Registration) -> Result<RegId> {
        unimplemented!()
    }

    async fn renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        unimplemented!()
    }

    async fn deregister(&self, reg_id: &RegId) -> Result<()> {
        unimplemented!()
    }

    async fn members(&self, op: &OpId) -> Result<Vec<GroupInfo>> {
        unimplemented!()
    }

    async fn registrations(&self, f: RegFilter, page: Page) -> Result<Paged<RegistrationInfo>> {
        unimplemented!()
    }

    async fn admit(&self, c: NewCall) -> Result<Admission> {
        unimplemented!()
    }

    async fn wait(&self, call: &CallId, until: Ts, recheck_at: Option<Ts>) -> Result<Transition> {
        unimplemented!()
    }

    async fn dispatch(&self, call: &CallId, d: DispatchSpec) -> Result<Transition> {
        unimplemented!()
    }

    async fn claim_invocations(&self, c: ClaimRequest) -> Result<Vec<Invocation>> {
        unimplemented!()
    }

    async fn complete(&self, a: &AttemptRef, r: AttemptResult, next: Next) -> Result<Completion> {
        unimplemented!()
    }

    async fn resolve(&self, r: Resolve) -> Result<Transition> {
        unimplemented!()
    }

    async fn progress(&self, p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        unimplemented!()
    }

    async fn cancel(&self, s: CallSelector, c: CancelRequest) -> Result<CancelResult> {
        unimplemented!()
    }

    async fn call(&self, id: &CallId) -> Result<Option<CallRecord>> {
        unimplemented!()
    }

    async fn calls(&self, f: CallFilter, page: Page) -> Result<Paged<CallSummary>> {
        unimplemented!()
    }

    async fn result(&self, id: &CallId) -> Result<Option<StoredResult>> {
        unimplemented!()
    }

    async fn dedup_record(&self, op: &OpId, scope: &str, key: &str) -> Result<Option<DedupRecord>> {
        unimplemented!()
    }

    async fn grant(&self, s: &StreamRef, granted_seq: u64, granted_bytes: u64) -> Result<()> {
        unimplemented!()
    }

    async fn stream_state(&self, s: &StreamRef) -> Result<StreamState> {
        unimplemented!()
    }

    async fn append(&self, s: &StreamRef, item: StreamItem) -> Result<AppendResult> {
        unimplemented!()
    }

    async fn read(&self, s: &StreamRef, from_seq: u64, max: u32) -> Result<Vec<StreamItem>> {
        unimplemented!()
    }

    async fn claim_expired(
        &self,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        unimplemented!()
    }

    async fn ack_expired(&self, kind: ExpiryKind, ids: &[ExpiryId]) -> Result<()> {
        unimplemented!()
    }

    async fn sweep(&self, kind: SweepKind, batch: u32) -> Result<u64> {
        unimplemented!()
    }

    async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream> {
        unimplemented!()
    }

    async fn unsubscribe(&self, channels: &[Channel]) -> Result<()> {
        unimplemented!()
    }

    async fn notify(&self, channel: Channel, event: Event) -> Result<()> {
        unimplemented!()
    }

    async fn put_dek(&self, dek: WrappedDek) -> Result<()> {
        unimplemented!()
    }

    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>> {
        unimplemented!()
    }

    async fn append_audit(&self, e: AuditEvent) -> Result<()> {
        unimplemented!()
    }

    async fn audit(&self, f: AuditFilter, page: Page) -> Result<Paged<AuditEvent>> {
        unimplemented!()
    }
}

#[cfg(test)]
#[path = "metered_backend_test.rs"]
mod metered_backend_test;
