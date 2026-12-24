//! A Backend for the harness's own tests: it records which methods ran, reads time from the injected clock,
//! answers each claim with one entry, delivers the events notified before a subscription, and refuses every
//! other method.

use std::collections::{BTreeSet, VecDeque};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use futures_core::Stream;
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, ContractPackage, OpId, RegId,
};
use ostrel_gateway_proto::ostrel::gateway::v1::{BranchResult, ExchangePattern, TraceContext};
use ostrel_values::{DekId, NodeId, Ts};

use crate::types::{
    Admission, AppendResult, AttemptProgress, AttemptResult, AttemptState, AuditEvent, AuditFilter,
    CallFilter, CallRecord, CallSelector, CallStatus, CallSummary, CancelRequest, CancelResult,
    Capabilities, Channel, ClaimId, ClaimRequest, Claimed, ClusterCounts, Completion,
    ContractChanges, ContractDeletion, DedupRecord, Deregistration, DispatchSpec, DispatchedClaim,
    Event, EventStream, Expired, ExpiryId, ExpiryKind, ExpirySubject, GroupInfo, Invocation,
    LeaseState, LocalClaim, NewCall, Next, NodeInfo, Page, Paged, PutRevision, RegFilter,
    RegRenewal, Registration, RegistrationInfo, Resolve, Revision, RevisionMeta, RevisionNumber,
    RevisionWrite, SamplerLease, Seq, SessionId, StoredResult, StreamItem, StreamRef, StreamState,
    SweepKind, Transition, WrappedDek,
};
use crate::{Backend, BackendError, Clock, ManualClock, Result};

pub(crate) const RECORDING_CAPABILITIES: Capabilities = Capabilities {
    native_expiry: false,
    notifications: true,
    durable: false,
    multi_node: false,
    max_value_bytes: 1024,
};

pub(crate) struct RecordingBackend {
    clock: Arc<ManualClock>,
    calls: Mutex<Vec<&'static str>>,
    notified: Mutex<Vec<Event>>,
    accepts_acks: bool,
}

impl RecordingBackend {
    pub(crate) fn new(clock: Arc<ManualClock>) -> Self {
        Self {
            clock,
            calls: Mutex::new(Vec::new()),
            notified: Mutex::new(Vec::new()),
            accepts_acks: false,
        }
    }

    /// Answers `ack_expired` with success instead of refusing it.
    pub(crate) fn accepting_acks(mut self) -> Self {
        self.accepts_acks = true;
        self
    }

    /// The methods that ran, in order.
    pub(crate) fn calls(&self) -> Vec<&'static str> {
        self.calls.lock().unwrap().clone()
    }

    pub(crate) fn clock(&self) -> &Arc<ManualClock> {
        &self.clock
    }

    /// The entry the `claim`-th `claim_expired` returns, counting from 1.
    pub(crate) fn claimed_expiry(claim: usize) -> Expired {
        Expired::new(
            ExpiryId::try_from(format!("expiry-{claim}")).unwrap(),
            ExpiryKind::CallDeadline,
            ExpirySubject::Call(CallId::generate()),
        )
        .unwrap()
    }

    fn claimed_invocation() -> Invocation {
        let attempt_ref = AttemptRef {
            call_id: CallId::generate(),
            branch: Branch::Unicast,
            attempt: AttemptNumber::FIRST,
        };
        Invocation {
            attempt_ref,
            op: "acme.orders.v1.Orders/Create".parse().unwrap(),
            revision: RevisionNumber::FIRST,
            exchange_pattern: ExchangePattern::RequestResponse,
            deadline: Ts::UNIX_EPOCH,
            idempotency_key: None,
            payload: Bytes::new(),
            metadata: Bytes::new(),
            forward: Bytes::new(),
            forwarded_token: None,
            trace: TraceContext::default(),
            lease_expires_at: Ts::UNIX_EPOCH,
            tenant: String::new(),
            declared_errors: Vec::new(),
            progress_interval: None,
            attempt_deadline: None,
            attempt_span_id: crate::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            encrypt_payloads: false,
        }
    }

    fn record(&self, method: &'static str) {
        self.calls.lock().unwrap().push(method);
    }

    fn refuse<T>(&self, method: &'static str) -> Result<T> {
        self.record(method);
        Err(BackendError::Invalid {
            detail: format!("{method} is not scripted"),
        })
    }
}

struct Delivered(VecDeque<Event>);

impl Stream for Delivered {
    type Item = Event;

    fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Event>> {
        Poll::Ready(self.0.pop_front())
    }
}

#[async_trait::async_trait]
impl Backend for RecordingBackend {
    fn capabilities(&self) -> &Capabilities {
        &RECORDING_CAPABILITIES
    }

    async fn now(&self) -> Result<Ts> {
        self.record("now");
        Ok(self.clock.now())
    }

    async fn layout_version(&self) -> Result<Option<u32>> {
        self.refuse("layout_version")
    }

    async fn migrate(&self, _to: u32) -> Result<()> {
        self.refuse("migrate")
    }

    async fn put_revision(&self, _w: RevisionWrite, _expect_seq: Seq) -> Result<PutRevision> {
        self.refuse("put_revision")
    }

    async fn delete_contract(
        &self,
        _package: &ContractPackage,
        _expect_seq: Seq,
        _ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        self.refuse("delete_contract")
    }

    async fn contracts(&self, _since: Seq) -> Result<ContractChanges> {
        self.refuse("contracts")
    }

    async fn revision(
        &self,
        _package: &ContractPackage,
        _rev: RevisionNumber,
    ) -> Result<Option<Revision>> {
        self.refuse("revision")
    }

    async fn revisions(&self, _package: &ContractPackage) -> Result<Vec<RevisionMeta>> {
        self.refuse("revisions")
    }

    async fn node_heartbeat(&self, _node: &NodeInfo, _ttl: Duration) -> Result<()> {
        self.refuse("node_heartbeat")
    }

    async fn node_leave(&self, _node_id: &NodeId) -> Result<()> {
        self.refuse("node_leave")
    }

    async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        self.refuse("nodes")
    }

    async fn acquire_sampler(&self, _node: &NodeId, _ttl: Duration) -> Result<SamplerLease> {
        self.refuse("acquire_sampler")
    }

    async fn release_sampler(&self, _node: &NodeId) -> Result<()> {
        self.refuse("release_sampler")
    }

    async fn cluster_counts(&self) -> Result<ClusterCounts> {
        self.refuse("cluster_counts")
    }

    async fn register(&self, _r: Registration) -> Result<RegId> {
        self.refuse("register")
    }

    async fn renew(&self, _session: &SessionId, _regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        self.refuse("renew")
    }

    async fn deregister(&self, _reg_id: &RegId) -> Result<Deregistration> {
        self.refuse("deregister")
    }

    async fn members(&self, _op: &OpId, _asker: &NodeId) -> Result<Vec<GroupInfo>> {
        self.refuse("members")
    }

    async fn registrations(&self, _f: RegFilter, _page: Page) -> Result<Paged<RegistrationInfo>> {
        self.refuse("registrations")
    }

    async fn admit(&self, _c: NewCall) -> Result<Admission> {
        self.refuse("admit")
    }

    async fn wait(
        &self,
        _call: &CallId,
        _until: Ts,
        _recheck_at: Option<Ts>,
    ) -> Result<Transition> {
        self.refuse("wait")
    }

    async fn dispatch(&self, _call: &CallId, _d: DispatchSpec) -> Result<Transition> {
        self.refuse("dispatch")
    }

    async fn dispatch_and_claim(
        &self,
        _call: &CallId,
        _d: DispatchSpec,
        _claim: LocalClaim,
    ) -> Result<DispatchedClaim> {
        self.refuse("dispatch_and_claim")
    }

    async fn claim_invocations(&self, _c: ClaimRequest) -> Result<Claimed> {
        self.record("claim_invocations");
        Ok(Claimed::complete(vec![Self::claimed_invocation()]))
    }

    async fn complete(
        &self,
        _a: &AttemptRef,
        _r: AttemptResult,
        _next: Next,
    ) -> Result<Completion> {
        self.refuse("complete")
    }

    async fn resolve(&self, _r: Resolve) -> Result<Transition> {
        self.refuse("resolve")
    }

    async fn progress(&self, _p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        self.refuse("progress")
    }

    async fn cancel(&self, _s: CallSelector, _c: CancelRequest) -> Result<CancelResult> {
        self.refuse("cancel")
    }

    async fn call(&self, _id: &CallId) -> Result<Option<CallRecord>> {
        self.refuse("call")
    }

    async fn call_status(&self, _id: &CallId) -> Result<Option<CallStatus>> {
        self.refuse("call_status")
    }

    async fn calls(&self, _f: CallFilter, _page: Page) -> Result<Paged<CallSummary>> {
        self.refuse("calls")
    }

    async fn result(&self, _id: &CallId) -> Result<Option<StoredResult>> {
        self.refuse("result")
    }

    async fn branch_results(
        &self,
        _id: &CallId,
        _excluded: &BTreeSet<String>,
    ) -> Result<Option<Vec<BranchResult>>> {
        self.refuse("branch_results")
    }

    async fn dedup_record(
        &self,
        _op: &OpId,
        _scope: &str,
        _key: &str,
    ) -> Result<Option<DedupRecord>> {
        self.refuse("dedup_record")
    }

    async fn grant(&self, _s: &StreamRef, _granted_seq: u64, _granted_bytes: u64) -> Result<()> {
        self.refuse("grant")
    }

    async fn stream_state(&self, _s: &StreamRef) -> Result<StreamState> {
        self.refuse("stream_state")
    }

    async fn append(&self, _s: &StreamRef, _item: StreamItem) -> Result<AppendResult> {
        self.refuse("append")
    }

    async fn streaming_calls_of(&self, _node_id: &NodeId) -> Result<Vec<CallId>> {
        self.refuse("streaming_calls_of")
    }

    async fn read(&self, _s: &StreamRef, _from_seq: u64, _max: u32) -> Result<Vec<StreamItem>> {
        self.refuse("read")
    }

    async fn claim_expired(
        &self,
        _claim_id: ClaimId,
        _kind: ExpiryKind,
        _batch: u32,
        _claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        self.record("claim_expired");
        let claim = self
            .calls()
            .iter()
            .filter(|method| **method == "claim_expired")
            .count();
        Ok(vec![Self::claimed_expiry(claim)])
    }

    async fn release_expired(&self, _kind: ExpiryKind, _claim_id: &ClaimId) -> Result<()> {
        self.record("release_expired");
        Ok(())
    }

    async fn ack_expired(
        &self,
        _kind: ExpiryKind,
        _claim_id: &ClaimId,
        _ids: &[ExpiryId],
    ) -> Result<()> {
        if self.accepts_acks {
            self.record("ack_expired");
            Ok(())
        } else {
            self.refuse("ack_expired")
        }
    }

    async fn sweep(&self, _kind: SweepKind, _batch: u32) -> Result<u64> {
        self.refuse("sweep")
    }

    async fn subscribe(&self, _channels: &[Channel]) -> Result<EventStream> {
        self.record("subscribe");
        let events = self.notified.lock().unwrap().iter().cloned().collect();
        Ok(Box::pin(Delivered(events)))
    }

    async fn unsubscribe(&self, _channels: &[Channel]) -> Result<()> {
        self.refuse("unsubscribe")
    }

    async fn notify(&self, _channel: Channel, event: Event) -> Result<()> {
        self.record("notify");
        self.notified.lock().unwrap().push(event);
        Ok(())
    }

    async fn put_dek(&self, _dek: WrappedDek) -> Result<()> {
        self.refuse("put_dek")
    }

    async fn dek(&self, _id: &DekId) -> Result<Option<WrappedDek>> {
        self.refuse("dek")
    }

    async fn append_audit(&self, _e: AuditEvent) -> Result<()> {
        self.refuse("append_audit")
    }

    async fn audit(&self, _f: AuditFilter, _page: Page) -> Result<Paged<AuditEvent>> {
        self.refuse("audit")
    }
}
