use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use ostrel_backend::types::{
    Admission, AppendResult, AttemptProgress, AttemptResult, AttemptState, AuditEvent, AuditFilter,
    CallFilter, CallRecord, CallSelector, CallSummary, CancelRequest, CancelResult, Capabilities,
    Channel, ClaimRequest, Completion, ContractChanges, DedupRecord, DispatchSpec, Event,
    EventStream, Expired, ExpiryId, ExpiryKind, GroupInfo, Invocation, LeaseState, NewCall, Next,
    NodeInfo, Page, Paged, PutRevision, RegFilter, RegRenewal, Registration, RegistrationInfo,
    Resolve, Revision, RevisionMeta, RevisionWrite, Seq, SessionId, StoredResult, StreamItem,
    StreamRef, StreamState, SweepKind, Transition, WrappedDek,
};
use ostrel_backend::{Backend, Clock, Result};
use ostrel_proto::identifiers::{
    AttemptRef, CallId, ContractPackage, DekId, NodeId, OpId, RegId, Ts,
};

use crate::error::MemoryBackendError;
use crate::state::State;

/// Nothing persists and nothing is shared beyond the process; payload size limits are the gateway's caps, not
/// this Backend's.
const CAPABILITIES: Capabilities = Capabilities {
    native_expiry: false,
    notifications: true,
    durable: false,
    multi_node: false,
    max_value_bytes: u64::MAX,
};

/// The Backend that keeps all state in this process.
pub struct MemoryBackend {
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
}

impl MemoryBackend {
    /// A Backend without state whose time comes from `clock`.
    pub fn new<C: Clock + 'static>(clock: Arc<C>) -> Self {
        Self {
            clock,
            state: Mutex::new(State::default()),
        }
    }

    /// A transition that panicked while holding the lock may have left the state half-changed, so the state is
    /// unusable from then on rather than recovered.
    fn lock(&self) -> Result<MutexGuard<'_, State>> {
        self.state
            .lock()
            .map_err(|_poisoned| MemoryBackendError::StatePoisoned.into())
    }
}

fn not_implemented<T>(method: &'static str) -> Result<T> {
    Err(MemoryBackendError::NotImplemented { method }.into())
}

#[async_trait::async_trait]
impl Backend for MemoryBackend {
    fn capabilities(&self) -> &Capabilities {
        &CAPABILITIES
    }

    async fn now(&self) -> Result<Ts> {
        let mut state = self.lock()?;
        Ok(state.time.observe(self.clock.now()))
    }

    async fn layout_version(&self) -> Result<Option<u32>> {
        not_implemented("layout_version")
    }

    async fn migrate(&self, _to: u32) -> Result<()> {
        not_implemented("migrate")
    }

    async fn put_revision(&self, _w: RevisionWrite, _expect_seq: Seq) -> Result<PutRevision> {
        not_implemented("put_revision")
    }

    async fn delete_contract(
        &self,
        _package: &ContractPackage,
        _expect_seq: Seq,
    ) -> Result<PutRevision> {
        not_implemented("delete_contract")
    }

    async fn contracts(&self, _since: Seq) -> Result<ContractChanges> {
        not_implemented("contracts")
    }

    async fn revision(&self, _package: &ContractPackage, _rev: u32) -> Result<Option<Revision>> {
        not_implemented("revision")
    }

    async fn revisions(&self, _package: &ContractPackage) -> Result<Vec<RevisionMeta>> {
        not_implemented("revisions")
    }

    async fn node_heartbeat(&self, _node: &NodeInfo, _ttl: Duration) -> Result<()> {
        not_implemented("node_heartbeat")
    }

    async fn node_leave(&self, _node_id: &NodeId) -> Result<()> {
        not_implemented("node_leave")
    }

    async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        not_implemented("nodes")
    }

    async fn register(&self, _r: Registration) -> Result<RegId> {
        not_implemented("register")
    }

    async fn renew(&self, _session: &SessionId, _regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        not_implemented("renew")
    }

    async fn deregister(&self, _reg_id: &RegId) -> Result<()> {
        not_implemented("deregister")
    }

    async fn members(&self, _op: &OpId) -> Result<Vec<GroupInfo>> {
        not_implemented("members")
    }

    async fn registrations(&self, _f: RegFilter, _page: Page) -> Result<Paged<RegistrationInfo>> {
        not_implemented("registrations")
    }

    async fn admit(&self, _c: NewCall) -> Result<Admission> {
        not_implemented("admit")
    }

    async fn wait(
        &self,
        _call: &CallId,
        _until: Ts,
        _recheck_at: Option<Ts>,
    ) -> Result<Transition> {
        not_implemented("wait")
    }

    async fn dispatch(&self, _call: &CallId, _d: DispatchSpec) -> Result<Transition> {
        not_implemented("dispatch")
    }

    async fn claim_invocations(&self, _c: ClaimRequest) -> Result<Vec<Invocation>> {
        not_implemented("claim_invocations")
    }

    async fn complete(
        &self,
        _a: &AttemptRef,
        _r: AttemptResult,
        _next: Next,
    ) -> Result<Completion> {
        not_implemented("complete")
    }

    async fn resolve(&self, _r: Resolve) -> Result<Transition> {
        not_implemented("resolve")
    }

    async fn progress(&self, _p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        not_implemented("progress")
    }

    async fn cancel(&self, _s: CallSelector, _c: CancelRequest) -> Result<CancelResult> {
        not_implemented("cancel")
    }

    async fn call(&self, _id: &CallId) -> Result<Option<CallRecord>> {
        not_implemented("call")
    }

    async fn calls(&self, _f: CallFilter, _page: Page) -> Result<Paged<CallSummary>> {
        not_implemented("calls")
    }

    async fn result(&self, _id: &CallId) -> Result<Option<StoredResult>> {
        not_implemented("result")
    }

    async fn dedup_record(
        &self,
        _op: &OpId,
        _scope: &str,
        _key: &str,
    ) -> Result<Option<DedupRecord>> {
        not_implemented("dedup_record")
    }

    async fn grant(&self, _s: &StreamRef, _granted_seq: u64, _granted_bytes: u64) -> Result<()> {
        not_implemented("grant")
    }

    async fn stream_state(&self, _s: &StreamRef) -> Result<StreamState> {
        not_implemented("stream_state")
    }

    async fn append(&self, _s: &StreamRef, _item: StreamItem) -> Result<AppendResult> {
        not_implemented("append")
    }

    async fn read(&self, _s: &StreamRef, _from_seq: u64, _max: u32) -> Result<Vec<StreamItem>> {
        not_implemented("read")
    }

    async fn claim_expired(
        &self,
        _kind: ExpiryKind,
        _batch: u32,
        _claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        not_implemented("claim_expired")
    }

    async fn ack_expired(&self, _kind: ExpiryKind, _ids: &[ExpiryId]) -> Result<()> {
        not_implemented("ack_expired")
    }

    async fn sweep(&self, _kind: SweepKind, _batch: u32) -> Result<u64> {
        not_implemented("sweep")
    }

    async fn subscribe(&self, _channels: &[Channel]) -> Result<EventStream> {
        not_implemented("subscribe")
    }

    async fn unsubscribe(&self, _channels: &[Channel]) -> Result<()> {
        not_implemented("unsubscribe")
    }

    async fn notify(&self, _channel: Channel, _event: Event) -> Result<()> {
        not_implemented("notify")
    }

    async fn put_dek(&self, _dek: WrappedDek) -> Result<()> {
        not_implemented("put_dek")
    }

    async fn dek(&self, _id: &DekId) -> Result<Option<WrappedDek>> {
        not_implemented("dek")
    }

    async fn append_audit(&self, _e: AuditEvent) -> Result<()> {
        not_implemented("append_audit")
    }

    async fn audit(&self, _f: AuditFilter, _page: Page) -> Result<Paged<AuditEvent>> {
        not_implemented("audit")
    }
}

#[cfg(test)]
#[path = "backend_test.rs"]
mod backend_test;
