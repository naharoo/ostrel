use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::pin::Pin;
use std::sync::{Arc, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use futures_core::Stream;
use ostrel_gateway_proto::identifiers::{
    AttemptRef, CallId, ContractPackage, GroupName, OpId, RegId,
};
use ostrel_gateway_proto::ostrel::gateway::v1::BranchResult;
use ostrel_values::{DekId, NodeId, Ts};

use super::faults::{ClaimFate, Delivery, Faults, InjectedFault, NotificationDelivery, PassOf};
use crate::types::{
    Admission, AppendResult, AttemptProgress, AttemptResult, AttemptState, AuditEvent, AuditFilter,
    CallFilter, CallRecord, CallSelector, CallStatus, CallSummary, CallsShown, CancelRequest,
    CancelResult, Capabilities, Channel, ClaimId, ClaimRequest, Claimed, ClusterCounts, Completion,
    ContractChanges, ContractDeletion, DedupRecord, Deregistration, DispatchSpec, DispatchedClaim,
    Event, EventStream, Expired, ExpiryId, ExpiryKind, GroupInfo, LeaseState, LiveCallLook,
    LocalClaim, NewCall, Next, NodeInfo, Page, Paged, PutRevision, RegFilter, RegRenewal,
    Registration, RegistrationInfo, Resolve, Revision, RevisionMeta, RevisionNumber, RevisionWrite,
    SamplerLease, Seq, SessionId, StoredResult, StreamItem, StreamRef, StreamState, SweepKind,
    Transition, WaitAnswer, WaitEntry, WrappedDek,
};
use crate::types::{
    AdmissionPeek, AnchorOpening, AnchorOwner, AnchoredClaim, ClaimAnchor, ClosureOwner,
    Confirmation, CreditDecision, CreditTaken, Fence, GatedClaim, GatedDispatch, GroupRoom,
    OpsClosing, PlacedAdmission, Placement, QuotaReservation, ReservationRequestId, Reserved,
    SlotHold, SlotHoldCursor,
};
use crate::{Backend, BackendError, Result, ShardableBackend};

/// Wraps any Backend and injects the [`Faults`] its tests set: unavailability, duplicated calls, claims whose
/// claimer dies, and dropped notifications. Without faults set it forwards every call unchanged.
pub struct FaultyBackend<B> {
    inner: B,
    faults: Arc<Faults>,
}

impl<B: Backend> FaultyBackend<B> {
    pub fn new(inner: B) -> Self {
        Self {
            inner,
            faults: Arc::new(Faults::default()),
        }
    }

    pub fn faults(&self) -> &Faults {
        &self.faults
    }

    /// The wrapped Backend, for calls that must bypass the faults.
    pub fn inner(&self) -> &B {
        &self.inner
    }

    async fn deliver<T, Call, Reply>(&self, call: Call) -> Result<T>
    where
        Call: Fn() -> Reply + Send,
        Reply: Future<Output = Result<T>> + Send,
    {
        if let Some(hold) = self.faults.hold() {
            hold.pass().await;
        }
        match self.faults.take_delivery() {
            Delivery::Unavailable => Err(BackendError::NotExecuted {
                source: Box::new(InjectedFault::Unavailable),
            }),
            Delivery::Once => call().await,
            Delivery::Twice => {
                let _lost_reply = call().await;
                call().await
            }
        }
    }

    /// Where a pass of `pass` begins: it panics, stops its thread or waits at a gate, as the faults say.
    async fn begin_pass(&self, pass: PassOf) {
        assert!(
            !self.faults.take_panic(pass),
            "a pass of {pass:?} panicked (injected fault)"
        );
        if let Some(block) = self.faults.blocking(pass) {
            block.enter();
        }
        if let Some(hold) = self.faults.pass_hold(pass) {
            hold.pass().await;
        }
    }

    async fn hold_if_limited(&self, room: &GroupRoom) {
        if !room.is_empty()
            && let Some(hold) = self.faults.limited_step_hold()
        {
            hold.pass().await;
        }
    }

    fn answer_unless_lost<T>(&self, room: &GroupRoom, answer: T) -> Result<T> {
        if self.faults.take_lost_step_answer(!room.is_empty()) {
            return Err(BackendError::Ambiguous {
                source: Box::new(InjectedFault::AnswerLost),
            });
        }
        Ok(answer)
    }

    async fn deliver_claim<T, Call, Reply>(&self, call: Call) -> Result<T>
    where
        T: Default,
        Call: Fn() -> Reply + Send,
        Reply: Future<Output = Result<T>> + Send,
    {
        let claimed = self.deliver(call).await?;
        match self.faults.take_claim_fate() {
            ClaimFate::Kept => Ok(claimed),
            ClaimFate::Dropped => Ok(T::default()),
        }
    }
}

/// A subscription that discards every event arriving while the faults drop notifications.
struct DroppableEvents {
    events: EventStream,
    faults: Arc<Faults>,
}

impl Stream for DroppableEvents {
    type Item = Event;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Event>> {
        loop {
            match self.events.as_mut().poll_next(cx) {
                Poll::Ready(Some(_dropped))
                    if self.faults.notification_delivery() == NotificationDelivery::Dropped => {}
                polled @ (Poll::Ready(_) | Poll::Pending) => return polled,
            }
        }
    }
}

#[async_trait::async_trait]
impl<B: Backend> Backend for FaultyBackend<B> {
    fn capabilities(&self) -> &Capabilities {
        self.inner.capabilities()
    }

    async fn now(&self) -> Result<Ts> {
        self.deliver(|| self.inner.now()).await
    }

    async fn layout_version(&self) -> Result<Option<u32>> {
        self.deliver(|| self.inner.layout_version()).await
    }

    async fn migrate(&self, to: u32) -> Result<()> {
        self.deliver(|| self.inner.migrate(to)).await
    }

    async fn put_revision(&self, w: RevisionWrite, expect_seq: Seq) -> Result<PutRevision> {
        self.deliver(|| self.inner.put_revision(w.clone(), expect_seq))
            .await
    }

    async fn delete_contract(
        &self,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        if let Some(hold) = self.faults.contract_deletion_hold() {
            hold.pass().await;
        }
        self.deliver(|| self.inner.delete_contract(package, expect_seq, ops))
            .await
    }

    async fn contracts(&self, since: Seq) -> Result<ContractChanges> {
        self.deliver(|| self.inner.contracts(since)).await
    }

    async fn revision(
        &self,
        package: &ContractPackage,
        rev: RevisionNumber,
    ) -> Result<Option<Revision>> {
        self.deliver(|| self.inner.revision(package, rev)).await
    }

    async fn revisions(&self, package: &ContractPackage) -> Result<Vec<RevisionMeta>> {
        self.deliver(|| self.inner.revisions(package)).await
    }

    async fn node_heartbeat(&self, node: &NodeInfo, ttl: Duration) -> Result<()> {
        self.deliver(|| self.inner.node_heartbeat(node, ttl)).await
    }

    async fn node_leave(&self, node_id: &NodeId) -> Result<()> {
        self.deliver(|| self.inner.node_leave(node_id)).await
    }

    async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        self.deliver(|| self.inner.nodes()).await
    }

    async fn acquire_sampler(&self, node: &NodeId, ttl: Duration) -> Result<SamplerLease> {
        self.deliver(|| self.inner.acquire_sampler(node, ttl)).await
    }

    async fn release_sampler(&self, node: &NodeId) -> Result<()> {
        self.deliver(|| self.inner.release_sampler(node)).await
    }

    async fn cluster_counts(&self) -> Result<ClusterCounts> {
        self.deliver(|| self.inner.cluster_counts()).await
    }

    async fn register(&self, r: Registration) -> Result<RegId> {
        self.deliver(|| self.inner.register(r.clone())).await
    }

    async fn renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        self.deliver(|| self.inner.renew(session, regs)).await
    }

    async fn deregister(&self, reg_id: &RegId) -> Result<Deregistration> {
        self.deliver(|| self.inner.deregister(reg_id)).await
    }

    async fn members(&self, op: &OpId, asker: &NodeId) -> Result<Vec<GroupInfo>> {
        self.deliver(|| self.inner.members(op, asker)).await
    }

    async fn registrations(&self, f: RegFilter, page: Page) -> Result<Paged<RegistrationInfo>> {
        self.deliver(|| self.inner.registrations(f.clone(), page.clone()))
            .await
    }

    async fn admit(&self, c: NewCall) -> Result<Admission> {
        let admission = self.deliver(|| self.inner.admit(c.clone())).await?;
        if let Admission::Admitted {
            call_id,
            admitted_at,
            ..
        } = &admission
            && self.faults.follows_stamped_times()
        {
            super::samples::admitted_at_stamp(*call_id, *admitted_at);
        }
        Ok(admission)
    }

    async fn wait(&self, entries: &[WaitEntry]) -> Result<Vec<WaitAnswer>> {
        self.deliver(|| self.inner.wait(entries)).await
    }

    async fn dispatch(&self, call: &CallId, d: DispatchSpec) -> Result<Transition> {
        self.deliver(|| self.inner.dispatch(call, d.clone())).await
    }

    async fn dispatch_and_claim(
        &self,
        call: &CallId,
        d: DispatchSpec,
        claim: LocalClaim,
    ) -> Result<DispatchedClaim> {
        self.deliver(|| {
            self.inner
                .dispatch_and_claim(call, d.clone(), claim.clone())
        })
        .await
    }

    async fn claim_invocations(&self, c: ClaimRequest) -> Result<Claimed> {
        self.deliver_claim(|| self.inner.claim_invocations(c.clone()))
            .await
    }

    async fn complete(&self, a: &AttemptRef, r: AttemptResult, next: Next) -> Result<Completion> {
        self.deliver(|| self.inner.complete(a, r.clone(), next.clone()))
            .await
    }

    async fn resolve(&self, r: Resolve) -> Result<Transition> {
        self.deliver(|| self.inner.resolve(r.clone())).await
    }

    async fn progress(&self, p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        self.deliver(|| self.inner.progress(p)).await
    }

    async fn cancel(&self, s: CallSelector, c: CancelRequest) -> Result<CancelResult> {
        self.deliver(|| self.inner.cancel(s.clone(), c.clone()))
            .await
    }

    async fn call(&self, id: &CallId) -> Result<Option<CallRecord>> {
        if let Some(hold) = self.faults.record_read_hold() {
            hold.pass().await;
        }
        self.deliver(|| self.inner.call(id)).await
    }

    async fn call_status(&self, id: &CallId) -> Result<Option<CallStatus>> {
        if let Some(hold) = self.faults.record_read_hold() {
            hold.pass().await;
        }
        self.deliver(|| self.inner.call_status(id)).await
    }

    async fn calls(&self, f: CallFilter, page: Page) -> Result<Paged<CallSummary>> {
        self.deliver(|| self.inner.calls(f.clone(), page.clone()))
            .await
    }

    async fn calls_shown(&self, f: CallFilter, page: Page) -> Result<CallsShown> {
        self.deliver(|| self.inner.calls_shown(f.clone(), page.clone()))
            .await
    }

    async fn result(&self, id: &CallId) -> Result<Option<StoredResult>> {
        self.deliver(|| self.inner.result(id)).await
    }

    async fn branch_results(
        &self,
        id: &CallId,
        excluded: &BTreeSet<String>,
    ) -> Result<Option<Vec<BranchResult>>> {
        self.deliver(|| self.inner.branch_results(id, excluded))
            .await
    }

    async fn dedup_record(&self, op: &OpId, scope: &str, key: &str) -> Result<Option<DedupRecord>> {
        self.deliver(|| self.inner.dedup_record(op, scope, key))
            .await
    }

    async fn grant(&self, s: &StreamRef, granted_seq: u64, granted_bytes: u64) -> Result<()> {
        self.deliver(|| self.inner.grant(s, granted_seq, granted_bytes))
            .await
    }

    async fn stream_state(&self, s: &StreamRef) -> Result<StreamState> {
        self.deliver(|| self.inner.stream_state(s)).await
    }

    async fn append(&self, s: &StreamRef, item: StreamItem) -> Result<AppendResult> {
        self.deliver(|| self.inner.append(s, item.clone())).await
    }

    async fn read(&self, s: &StreamRef, from_seq: u64, max: u32) -> Result<Vec<StreamItem>> {
        self.deliver(|| self.inner.read(s, from_seq, max)).await
    }

    async fn streaming_calls_of(&self, node_id: &NodeId) -> Result<Vec<CallId>> {
        self.deliver(|| self.inner.streaming_calls_of(node_id))
            .await
    }

    async fn claim_expired(
        &self,
        claim_id: ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        self.begin_pass(PassOf::Reaper(kind)).await;
        // Taken inside the delivery, past any gate, and kept until the claim time is recorded: a test that moves
        // the clock must not get ahead of a claim whose time it has yet to be told.
        let still = std::sync::Mutex::new(None);
        let (due, claimed_at) = self
            .deliver_claim(|| {
                let claim_id = claim_id.clone();
                let still = &still;
                async move {
                    let timed = self.faults.claims_to_panic_of(kind) > 0;
                    if timed
                        && still
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .is_none()
                    {
                        let guard = self.faults.hold_clock_still().await;
                        *still.lock().unwrap_or_else(PoisonError::into_inner) = Some(guard);
                    }
                    let due = self
                        .inner
                        .claim_expired(claim_id, kind, batch, claim_ttl)
                        .await?;
                    let claimed_at = if timed && !due.is_empty() {
                        self.inner.now().await.ok()
                    } else {
                        None
                    };
                    Ok((due, claimed_at))
                }
            })
            .await?;
        let panics = !due.is_empty() && self.faults.take_panic_after_claim(kind);
        if panics && let Some(claimed_at) = claimed_at {
            let entries = due.iter().map(|entry| entry.id().clone()).collect();
            self.faults.record_claimed_at(kind, claimed_at, entries);
        }
        assert!(
            !panics,
            "a claim of {kind:?} panicked after it took entries (injected fault)"
        );
        Ok(due)
    }

    async fn release_expired(&self, kind: ExpiryKind, claim_id: &ClaimId) -> Result<()> {
        self.deliver(|| self.inner.release_expired(kind, claim_id))
            .await
    }

    async fn ack_expired(
        &self,
        kind: ExpiryKind,
        claim_id: &ClaimId,
        ids: &[ExpiryId],
    ) -> Result<()> {
        let acked_at = self
            .deliver(|| async move {
                let timed = self.faults.awaits_ack_time(kind, ids);
                let _still = if timed {
                    Some(self.faults.hold_clock_still().await)
                } else {
                    None
                };
                self.inner.ack_expired(kind, claim_id, ids).await?;
                Ok(if timed {
                    self.inner.now().await.ok()
                } else {
                    None
                })
            })
            .await?;
        if let Some(acked_at) = acked_at {
            self.faults.record_acked_at(kind, ids, acked_at);
        }
        Ok(())
    }

    async fn sweep(&self, kind: SweepKind, batch: u32) -> Result<u64> {
        self.begin_pass(PassOf::Sweeper(kind)).await;
        self.deliver(|| self.inner.sweep(kind, batch)).await
    }

    async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream> {
        if let Some(hold) = self.faults.subscription_hold() {
            hold.pass().await;
        }
        let events = self.deliver(|| self.inner.subscribe(channels)).await?;
        Ok(Box::pin(DroppableEvents {
            events,
            faults: Arc::clone(&self.faults),
        }))
    }

    async fn unsubscribe(&self, channels: &[Channel]) -> Result<()> {
        self.deliver(|| self.inner.unsubscribe(channels)).await
    }

    async fn notify(&self, channel: Channel, event: Event) -> Result<()> {
        self.deliver(|| self.inner.notify(channel.clone(), event.clone()))
            .await
    }

    async fn put_dek(&self, dek: WrappedDek) -> Result<()> {
        self.deliver(|| self.inner.put_dek(dek.clone())).await
    }

    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>> {
        self.deliver(|| self.inner.dek(id)).await
    }

    async fn append_audit(&self, e: AuditEvent) -> Result<()> {
        if let Some(hold) = self.faults.audit_hold() {
            hold.pass().await;
        }
        self.deliver(|| self.inner.append_audit(e.clone())).await
    }

    async fn audit(&self, f: AuditFilter, page: Page) -> Result<Paged<AuditEvent>> {
        self.deliver(|| self.inner.audit(f.clone(), page.clone()))
            .await
    }
}

#[cfg(test)]
#[path = "faulty_backend_test.rs"]
mod faulty_backend_test;

#[async_trait::async_trait]
impl<B: ShardableBackend> ShardableBackend for FaultyBackend<B> {
    async fn reserve_quota(&self, r: QuotaReservation) -> Result<Reserved> {
        self.deliver(|| self.inner.reserve_quota(r.clone())).await
    }

    async fn confirm_quota(&self, key_hash: [u8; 32], holder: &CallId) -> Result<Confirmation> {
        self.deliver(|| self.inner.confirm_quota(key_hash, holder))
            .await
    }

    async fn release_quota(
        &self,
        key_hash: [u8; 32],
        holder: &CallId,
        request: &ReservationRequestId,
    ) -> Result<bool> {
        self.deliver(|| self.inner.release_quota(key_hash, holder, request))
            .await
    }

    async fn free_place(&self, key_hash: [u8; 32], holder: &CallId) -> Result<bool> {
        self.deliver(|| self.inner.free_place(key_hash, holder))
            .await
    }

    async fn slot_holds(&self, after: Option<SlotHoldCursor>, batch: u32) -> Result<Vec<SlotHold>> {
        self.deliver(|| self.inner.slot_holds(after, batch)).await
    }

    async fn peek_admission(&self, c: &NewCall) -> Result<AdmissionPeek> {
        self.deliver(|| self.inner.peek_admission(c)).await
    }

    async fn admit_placed(&self, c: NewCall, placement: Placement) -> Result<PlacedAdmission> {
        if let Some(hold) = self.faults.admission_hold() {
            hold.pass().await;
        }
        if self.faults.take_failed_admission() {
            return Err(BackendError::NotExecuted {
                source: Box::new(InjectedFault::Unavailable),
            });
        }
        self.deliver(|| self.inner.admit_placed(c.clone(), placement))
            .await
    }

    async fn open_claim_anchor(
        &self,
        claim: &AnchoredClaim,
        owner: &AnchorOwner,
        lease: Duration,
        retention: Duration,
    ) -> Result<AnchorOpening> {
        self.deliver(|| self.inner.open_claim_anchor(claim, owner, lease, retention))
            .await
    }

    async fn settle_claim_anchor(
        &self,
        claim: &AnchoredClaim,
        owner: &AnchorOwner,
        to: ClaimAnchor,
        retention: Duration,
    ) -> Result<()> {
        self.deliver(|| self.inner.settle_claim_anchor(claim, owner, to, retention))
            .await
    }

    async fn close_ops(
        &self,
        owner: &ClosureOwner,
        ops: &BTreeSet<OpId>,
        lease: Duration,
    ) -> Result<OpsClosing> {
        self.deliver(|| self.inner.close_ops(owner, ops, lease))
            .await
    }

    async fn ops_closed_for(&self, owner: &ClosureOwner, ops: &BTreeSet<OpId>) -> Result<bool> {
        self.deliver(|| self.inner.ops_closed_for(owner, ops)).await
    }

    async fn reclaim_ops(&self, package: &ContractPackage, ops: &BTreeSet<OpId>) -> Result<bool> {
        self.deliver(|| self.inner.reclaim_ops(package, ops)).await
    }

    async fn look_for_live_call(
        &self,
        op: &OpId,
        after: Option<&CallId>,
        limit: NonZeroU32,
    ) -> Result<LiveCallLook> {
        if self.faults.take_unfinished_look() {
            return Ok(LiveCallLook::More {
                after: CallId::generate(),
            });
        }
        self.deliver(|| self.inner.look_for_live_call(op, after, limit))
            .await
    }

    async fn clear_lapsed_op_closures(&self, ops: &BTreeSet<OpId>) -> Result<()> {
        self.deliver(|| self.inner.clear_lapsed_op_closures(ops))
            .await
    }

    async fn delete_contract_closed(
        &self,
        owner: &ClosureOwner,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        if let Some(hold) = self.faults.contract_deletion_hold() {
            hold.pass().await;
        }
        self.deliver(|| {
            self.inner
                .delete_contract_closed(owner, package, expect_seq, ops)
        })
        .await
    }

    async fn reopen_ops(&self, owner: &ClosureOwner, ops: &BTreeSet<OpId>) -> Result<()> {
        self.deliver(|| self.inner.reopen_ops(owner, ops)).await
    }

    async fn fence_admission(&self, call_id: &CallId, retention: Duration) -> Result<Fence> {
        self.deliver(|| self.inner.fence_admission(call_id, retention))
            .await
    }

    async fn take_credit(
        &self,
        reg_id: &RegId,
        session: &SessionId,
        claim_id: &ClaimId,
    ) -> Result<CreditTaken> {
        self.deliver(|| self.inner.take_credit(reg_id, session, claim_id))
            .await
    }

    async fn give_credit(&self, reg_id: &RegId, claim_id: &ClaimId) -> Result<()> {
        self.deliver(|| self.inner.give_credit(reg_id, claim_id))
            .await
    }

    async fn spend_credits(
        &self,
        reg_id: &RegId,
        claim_id: &ClaimId,
        invocations: u32,
    ) -> Result<()> {
        self.deliver(|| self.inner.spend_credits(reg_id, claim_id, invocations))
            .await
    }

    async fn settle_credits(
        &self,
        reg_id: &RegId,
        claim_id: &ClaimId,
        invocations: u32,
    ) -> Result<()> {
        self.deliver(|| self.inner.settle_credits(reg_id, claim_id, invocations))
            .await
    }

    async fn free_credits(&self, reg_ids: &[RegId]) -> Result<Vec<u32>> {
        self.deliver(|| self.inner.free_credits(reg_ids)).await
    }

    async fn dispatch_and_claim_gated(
        &self,
        call: &CallId,
        d: DispatchSpec,
        claim: LocalClaim,
        credit: Option<CreditDecision>,
        room: &GroupRoom,
    ) -> Result<GatedDispatch> {
        self.hold_if_limited(room).await;
        let answer = self
            .deliver(|| {
                self.inner
                    .dispatch_and_claim_gated(call, d.clone(), claim.clone(), credit, room)
            })
            .await?;
        self.answer_unless_lost(room, answer)
    }

    async fn claim_invocations_gated(
        &self,
        c: ClaimRequest,
        room: &GroupRoom,
    ) -> Result<GatedClaim> {
        self.hold_if_limited(room).await;
        let answer = self
            .deliver_claim(|| self.inner.claim_invocations_gated(c.clone(), room))
            .await?;
        self.answer_unless_lost(room, answer)
    }

    async fn group_running(&self, op: &OpId, group: &GroupName) -> Result<u32> {
        if let Some(hold) = self.faults.group_count_hold() {
            hold.pass().await;
        }
        self.deliver(|| self.inner.group_running(op, group)).await
    }

    async fn lock_group(
        &self,
        op: &OpId,
        group: &GroupName,
        holder: &ClaimId,
        lease: Duration,
    ) -> Result<bool> {
        self.deliver(|| self.inner.lock_group(op, group, holder, lease))
            .await
    }

    async fn unlock_group(&self, op: &OpId, group: &GroupName, holder: &ClaimId) -> Result<()> {
        self.deliver(|| self.inner.unlock_group(op, group, holder))
            .await
    }

    async fn replay_claim(&self, c: &ClaimRequest) -> Result<Option<Claimed>> {
        self.deliver(|| self.inner.replay_claim(c)).await
    }

    async fn replay_expired(
        &self,
        claim_id: &ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Option<Vec<Expired>>> {
        self.deliver(|| self.inner.replay_expired(claim_id, kind, batch, claim_ttl))
            .await
    }
}
