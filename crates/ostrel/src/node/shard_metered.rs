//! One shard of a sharded Backend as the node's metrics see it: every method the router calls on the shard is timed
//! and counted under the shard's index, by method and by the kind of its failure.

use std::sync::Arc;

use ostrel_backend::types::{
    Admission, AdmissionPeek, AnchorOpening, AnchorOwner, AnchoredClaim, AppendResult,
    AttemptProgress, AttemptResult, AttemptState, AuditEvent, AuditFilter, CallFilter, CallRecord,
    CallSelector, CallStatus, CallSummary, CancelRequest, CancelResult, Capabilities, Channel,
    ClaimAnchor, ClaimId, ClaimRequest, Claimed, ClosureOwner, ClusterCounts, Completion,
    Confirmation, ContractChanges, ContractDeletion, CreditDecision, CreditTaken, DedupRecord,
    Deregistration, DispatchSpec, DispatchedClaim, Event, EventStream, Expired, ExpiryId,
    ExpiryKind, Fence, GatedClaim, GatedDispatch, GroupInfo, GroupRoom, LeaseState, LiveCallLook,
    LocalClaim, NewCall, Next, NodeInfo, OpsClosing, Page, Paged, PlacedAdmission, Placement,
    PutRevision, QuotaReservation, RegFilter, RegRenewal, Registration, RegistrationInfo,
    ReservationRequestId, Reserved, Resolve, Revision, RevisionMeta, RevisionNumber, RevisionWrite,
    SamplerLease, Seq, SessionId, SlotHold, SlotHoldCursor, StoredResult, StreamItem, StreamRef,
    StreamState, SweepKind, Transition, WaitAnswer, WaitEntry, WrappedDek,
};
use ostrel_backend::{Backend, Result, ShardableBackend};
use ostrel_core::metrics::Metrics;
use ostrel_gateway_proto::identifiers::{
    AttemptRef, CallId, ContractPackage, GroupName, OpId, RegId,
};
use ostrel_gateway_proto::ostrel::gateway::v1::BranchResult;
use ostrel_values::{DekId, NodeId, Ts};
use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::time::Duration;
use tokio::time::Instant;

/// A shard that measures what passes through it.
pub struct ShardMetered<B> {
    inner: B,
    shard: String,
    metrics: Option<Arc<Metrics>>,
}

impl<B> ShardMetered<B> {
    /// `shard` is the index of the shard in the slot map, which is the label its series carry. Without `metrics`
    /// the shard is passed through as it is: a command that only opens the Backend counts nothing.
    pub fn new(inner: B, shard: u16, metrics: Option<Arc<Metrics>>) -> Self {
        Self {
            inner,
            shard: shard.to_string(),
            metrics,
        }
    }

    /// The shard this measures.
    pub fn inner(&self) -> &B {
        &self.inner
    }

    async fn measured<T>(
        &self,
        method: &'static str,
        call: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        let started = Instant::now();
        let answered = call.await;
        if let Some(metrics) = &self.metrics {
            metrics.backend_request(
                &self.shard,
                method,
                started.elapsed(),
                answered.as_ref().err(),
            );
        }
        answered
    }
}

#[async_trait::async_trait]
impl<B: ShardableBackend> Backend for ShardMetered<B> {
    fn capabilities(&self) -> &Capabilities {
        self.inner.capabilities()
    }

    async fn now(&self) -> Result<Ts> {
        self.measured("now", self.inner.now()).await
    }

    async fn layout_version(&self) -> Result<Option<u32>> {
        self.measured("layout_version", self.inner.layout_version())
            .await
    }

    async fn migrate(&self, to: u32) -> Result<()> {
        self.measured("migrate", self.inner.migrate(to)).await
    }

    async fn put_revision(&self, w: RevisionWrite, expect_seq: Seq) -> Result<PutRevision> {
        self.measured("put_revision", self.inner.put_revision(w, expect_seq))
            .await
    }

    async fn delete_contract(
        &self,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        self.measured(
            "delete_contract",
            self.inner.delete_contract(package, expect_seq, ops),
        )
        .await
    }

    async fn contracts(&self, since: Seq) -> Result<ContractChanges> {
        self.measured("contracts", self.inner.contracts(since))
            .await
    }

    async fn revision(
        &self,
        package: &ContractPackage,
        rev: RevisionNumber,
    ) -> Result<Option<Revision>> {
        self.measured("revision", self.inner.revision(package, rev))
            .await
    }

    async fn revisions(&self, package: &ContractPackage) -> Result<Vec<RevisionMeta>> {
        self.measured("revisions", self.inner.revisions(package))
            .await
    }

    async fn node_heartbeat(&self, node: &NodeInfo, ttl: Duration) -> Result<()> {
        self.measured("node_heartbeat", self.inner.node_heartbeat(node, ttl))
            .await
    }

    async fn node_leave(&self, node_id: &NodeId) -> Result<()> {
        self.measured("node_leave", self.inner.node_leave(node_id))
            .await
    }

    async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        self.measured("nodes", self.inner.nodes()).await
    }

    async fn acquire_sampler(&self, node: &NodeId, ttl: Duration) -> Result<SamplerLease> {
        self.measured("acquire_sampler", self.inner.acquire_sampler(node, ttl))
            .await
    }

    async fn release_sampler(&self, node: &NodeId) -> Result<()> {
        self.measured("release_sampler", self.inner.release_sampler(node))
            .await
    }

    async fn cluster_counts(&self) -> Result<ClusterCounts> {
        self.measured("cluster_counts", self.inner.cluster_counts())
            .await
    }

    async fn register(&self, r: Registration) -> Result<RegId> {
        self.measured("register", self.inner.register(r)).await
    }

    async fn renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        self.measured("renew", self.inner.renew(session, regs))
            .await
    }

    async fn deregister(&self, reg_id: &RegId) -> Result<Deregistration> {
        self.measured("deregister", self.inner.deregister(reg_id))
            .await
    }

    async fn members(&self, op: &OpId, asker: &NodeId) -> Result<Vec<GroupInfo>> {
        self.measured("members", self.inner.members(op, asker))
            .await
    }

    async fn registrations(&self, f: RegFilter, page: Page) -> Result<Paged<RegistrationInfo>> {
        self.measured("registrations", self.inner.registrations(f, page))
            .await
    }

    async fn admit(&self, c: NewCall) -> Result<Admission> {
        self.measured("admit", self.inner.admit(c)).await
    }

    async fn wait(&self, entries: &[WaitEntry]) -> Result<Vec<WaitAnswer>> {
        self.measured("wait", self.inner.wait(entries)).await
    }

    async fn dispatch(&self, call: &CallId, d: DispatchSpec) -> Result<Transition> {
        self.measured("dispatch", self.inner.dispatch(call, d))
            .await
    }

    async fn claim_invocations(&self, c: ClaimRequest) -> Result<Claimed> {
        self.measured("claim_invocations", self.inner.claim_invocations(c))
            .await
    }

    async fn dispatch_and_claim(
        &self,
        call: &CallId,
        d: DispatchSpec,
        claim: LocalClaim,
    ) -> Result<DispatchedClaim> {
        self.measured(
            "dispatch_and_claim",
            self.inner.dispatch_and_claim(call, d, claim),
        )
        .await
    }

    async fn complete(&self, a: &AttemptRef, r: AttemptResult, next: Next) -> Result<Completion> {
        self.measured("complete", self.inner.complete(a, r, next))
            .await
    }

    async fn resolve(&self, r: Resolve) -> Result<Transition> {
        self.measured("resolve", self.inner.resolve(r)).await
    }

    async fn progress(&self, p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        self.measured("progress", self.inner.progress(p)).await
    }

    async fn cancel(&self, s: CallSelector, c: CancelRequest) -> Result<CancelResult> {
        self.measured("cancel", self.inner.cancel(s, c)).await
    }

    async fn call(&self, id: &CallId) -> Result<Option<CallRecord>> {
        self.measured("call", self.inner.call(id)).await
    }

    async fn call_status(&self, id: &CallId) -> Result<Option<CallStatus>> {
        self.measured("call_status", self.inner.call_status(id))
            .await
    }

    async fn calls(&self, f: CallFilter, page: Page) -> Result<Paged<CallSummary>> {
        self.measured("calls", self.inner.calls(f, page)).await
    }

    async fn result(&self, id: &CallId) -> Result<Option<StoredResult>> {
        self.measured("result", self.inner.result(id)).await
    }

    async fn branch_results(
        &self,
        id: &CallId,
        excluded: &BTreeSet<String>,
    ) -> Result<Option<Vec<BranchResult>>> {
        self.measured("branch_results", self.inner.branch_results(id, excluded))
            .await
    }

    async fn dedup_record(&self, op: &OpId, scope: &str, key: &str) -> Result<Option<DedupRecord>> {
        self.measured("dedup_record", self.inner.dedup_record(op, scope, key))
            .await
    }

    async fn grant(&self, s: &StreamRef, granted_seq: u64, granted_bytes: u64) -> Result<()> {
        self.measured("grant", self.inner.grant(s, granted_seq, granted_bytes))
            .await
    }

    async fn stream_state(&self, s: &StreamRef) -> Result<StreamState> {
        self.measured("stream_state", self.inner.stream_state(s))
            .await
    }

    async fn append(&self, s: &StreamRef, item: StreamItem) -> Result<AppendResult> {
        self.measured("append", self.inner.append(s, item)).await
    }

    async fn read(&self, s: &StreamRef, from_seq: u64, max: u32) -> Result<Vec<StreamItem>> {
        self.measured("read", self.inner.read(s, from_seq, max))
            .await
    }

    async fn streaming_calls_of(&self, node_id: &NodeId) -> Result<Vec<CallId>> {
        self.measured("streaming_calls_of", self.inner.streaming_calls_of(node_id))
            .await
    }

    async fn claim_expired(
        &self,
        claim_id: ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        self.measured(
            "claim_expired",
            self.inner.claim_expired(claim_id, kind, batch, claim_ttl),
        )
        .await
    }

    async fn release_expired(&self, kind: ExpiryKind, claim_id: &ClaimId) -> Result<()> {
        self.measured(
            "release_expired",
            self.inner.release_expired(kind, claim_id),
        )
        .await
    }

    async fn ack_expired(
        &self,
        kind: ExpiryKind,
        claim_id: &ClaimId,
        ids: &[ExpiryId],
    ) -> Result<()> {
        self.measured("ack_expired", self.inner.ack_expired(kind, claim_id, ids))
            .await
    }

    async fn sweep(&self, kind: SweepKind, batch: u32) -> Result<u64> {
        self.measured("sweep", self.inner.sweep(kind, batch)).await
    }

    async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream> {
        self.measured("subscribe", self.inner.subscribe(channels))
            .await
    }

    async fn unsubscribe(&self, channels: &[Channel]) -> Result<()> {
        self.measured("unsubscribe", self.inner.unsubscribe(channels))
            .await
    }

    async fn notify(&self, channel: Channel, event: Event) -> Result<()> {
        self.measured("notify", self.inner.notify(channel, event))
            .await
    }

    async fn put_dek(&self, dek: WrappedDek) -> Result<()> {
        self.measured("put_dek", self.inner.put_dek(dek)).await
    }

    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>> {
        self.measured("dek", self.inner.dek(id)).await
    }

    async fn append_audit(&self, e: AuditEvent) -> Result<()> {
        self.measured("append_audit", self.inner.append_audit(e))
            .await
    }

    async fn audit(&self, f: AuditFilter, page: Page) -> Result<Paged<AuditEvent>> {
        self.measured("audit", self.inner.audit(f, page)).await
    }
}

#[async_trait::async_trait]
impl<B: ShardableBackend> ShardableBackend for ShardMetered<B> {
    async fn reserve_quota(&self, r: QuotaReservation) -> Result<Reserved> {
        self.measured("reserve_quota", self.inner.reserve_quota(r))
            .await
    }

    async fn confirm_quota(&self, key_hash: [u8; 32], holder: &CallId) -> Result<Confirmation> {
        self.measured("confirm_quota", self.inner.confirm_quota(key_hash, holder))
            .await
    }

    async fn release_quota(
        &self,
        key_hash: [u8; 32],
        holder: &CallId,
        request: &ReservationRequestId,
    ) -> Result<bool> {
        self.measured(
            "release_quota",
            self.inner.release_quota(key_hash, holder, request),
        )
        .await
    }

    async fn free_place(&self, key_hash: [u8; 32], holder: &CallId) -> Result<bool> {
        self.measured("free_place", self.inner.free_place(key_hash, holder))
            .await
    }

    async fn slot_holds(&self, after: Option<SlotHoldCursor>, batch: u32) -> Result<Vec<SlotHold>> {
        self.measured("slot_holds", self.inner.slot_holds(after, batch))
            .await
    }

    async fn peek_admission(&self, c: &NewCall) -> Result<AdmissionPeek> {
        self.measured("peek_admission", self.inner.peek_admission(c))
            .await
    }

    async fn admit_placed(&self, c: NewCall, placement: Placement) -> Result<PlacedAdmission> {
        self.measured("admit_placed", self.inner.admit_placed(c, placement))
            .await
    }

    async fn fence_admission(&self, call_id: &CallId, retention: Duration) -> Result<Fence> {
        self.measured(
            "fence_admission",
            self.inner.fence_admission(call_id, retention),
        )
        .await
    }

    async fn take_credit(
        &self,
        reg_id: &RegId,
        session: &SessionId,
        claim_id: &ClaimId,
    ) -> Result<CreditTaken> {
        self.measured(
            "take_credit",
            self.inner.take_credit(reg_id, session, claim_id),
        )
        .await
    }

    async fn give_credit(&self, reg_id: &RegId, claim_id: &ClaimId) -> Result<()> {
        self.measured("give_credit", self.inner.give_credit(reg_id, claim_id))
            .await
    }

    async fn spend_credits(
        &self,
        reg_id: &RegId,
        claim_id: &ClaimId,
        invocations: u32,
    ) -> Result<()> {
        self.measured(
            "spend_credits",
            self.inner.spend_credits(reg_id, claim_id, invocations),
        )
        .await
    }

    async fn settle_credits(
        &self,
        reg_id: &RegId,
        claim_id: &ClaimId,
        invocations: u32,
    ) -> Result<()> {
        self.measured(
            "settle_credits",
            self.inner.settle_credits(reg_id, claim_id, invocations),
        )
        .await
    }

    async fn free_credits(&self, reg_ids: &[RegId]) -> Result<Vec<u32>> {
        self.measured("free_credits", self.inner.free_credits(reg_ids))
            .await
    }

    async fn dispatch_and_claim_gated(
        &self,
        call: &CallId,
        d: DispatchSpec,
        claim: LocalClaim,
        credit: Option<CreditDecision>,
        room: &GroupRoom,
    ) -> Result<GatedDispatch> {
        self.measured(
            "dispatch_and_claim_gated",
            self.inner
                .dispatch_and_claim_gated(call, d, claim, credit, room),
        )
        .await
    }

    async fn claim_invocations_gated(
        &self,
        c: ClaimRequest,
        room: &GroupRoom,
    ) -> Result<GatedClaim> {
        self.measured(
            "claim_invocations_gated",
            self.inner.claim_invocations_gated(c, room),
        )
        .await
    }

    async fn group_running(&self, op: &OpId, group: &GroupName) -> Result<u32> {
        self.measured("group_running", self.inner.group_running(op, group))
            .await
    }

    async fn lock_group(
        &self,
        op: &OpId,
        group: &GroupName,
        holder: &ClaimId,
        lease: Duration,
    ) -> Result<bool> {
        self.measured(
            "lock_group",
            self.inner.lock_group(op, group, holder, lease),
        )
        .await
    }

    async fn unlock_group(&self, op: &OpId, group: &GroupName, holder: &ClaimId) -> Result<()> {
        self.measured("unlock_group", self.inner.unlock_group(op, group, holder))
            .await
    }

    async fn replay_claim(&self, c: &ClaimRequest) -> Result<Option<Claimed>> {
        self.measured("replay_claim", self.inner.replay_claim(c))
            .await
    }

    async fn replay_expired(
        &self,
        claim_id: &ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Option<Vec<Expired>>> {
        self.measured(
            "replay_expired",
            self.inner.replay_expired(claim_id, kind, batch, claim_ttl),
        )
        .await
    }

    async fn open_claim_anchor(
        &self,
        claim: &AnchoredClaim,
        owner: &AnchorOwner,
        lease: Duration,
        retention: Duration,
    ) -> Result<AnchorOpening> {
        self.measured(
            "open_claim_anchor",
            self.inner.open_claim_anchor(claim, owner, lease, retention),
        )
        .await
    }

    async fn close_ops(
        &self,
        owner: &ClosureOwner,
        ops: &BTreeSet<OpId>,
        lease: Duration,
    ) -> Result<OpsClosing> {
        self.measured("close_ops", self.inner.close_ops(owner, ops, lease))
            .await
    }

    async fn ops_closed_for(&self, owner: &ClosureOwner, ops: &BTreeSet<OpId>) -> Result<bool> {
        self.measured("ops_closed_for", self.inner.ops_closed_for(owner, ops))
            .await
    }

    async fn reclaim_ops(&self, package: &ContractPackage, ops: &BTreeSet<OpId>) -> Result<bool> {
        self.measured("reclaim_ops", self.inner.reclaim_ops(package, ops))
            .await
    }

    async fn look_for_live_call(
        &self,
        op: &OpId,
        after: Option<&CallId>,
        limit: NonZeroU32,
    ) -> Result<LiveCallLook> {
        self.measured(
            "look_for_live_call",
            self.inner.look_for_live_call(op, after, limit),
        )
        .await
    }

    async fn clear_lapsed_op_closures(&self, ops: &BTreeSet<OpId>) -> Result<()> {
        self.measured(
            "clear_lapsed_op_closures",
            self.inner.clear_lapsed_op_closures(ops),
        )
        .await
    }

    async fn delete_contract_closed(
        &self,
        owner: &ClosureOwner,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        self.measured(
            "delete_contract_closed",
            self.inner
                .delete_contract_closed(owner, package, expect_seq, ops),
        )
        .await
    }

    async fn reopen_ops(&self, owner: &ClosureOwner, ops: &BTreeSet<OpId>) -> Result<()> {
        self.measured("reopen_ops", self.inner.reopen_ops(owner, ops))
            .await
    }

    async fn settle_claim_anchor(
        &self,
        claim: &AnchoredClaim,
        owner: &AnchorOwner,
        to: ClaimAnchor,
        retention: Duration,
    ) -> Result<()> {
        self.measured(
            "settle_claim_anchor",
            self.inner.settle_claim_anchor(claim, owner, to, retention),
        )
        .await
    }
}

#[cfg(test)]
#[path = "shard_metered_test.rs"]
mod shard_metered_test;
