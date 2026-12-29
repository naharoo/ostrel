use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ostrel_backend::types::{
    Admission, AppendResult, AttemptProgress, AttemptResult, AttemptState, AuditEvent, AuditFilter,
    CallFilter, CallRecord, CallSelector, CallStatus, CallSummary, CancelRequest, CancelResult,
    Capabilities, Channel, ClaimId, ClaimRequest, Claimed, ClusterCounts, Completion,
    ContractChanges, ContractDeletion, DedupRecord, Deregistration, DispatchSpec, DispatchedClaim,
    Event, EventStream, Expired, ExpiryId, ExpiryKind, GroupInfo, LeaseState, LocalClaim, NewCall,
    Next, NodeInfo, Page, Paged, PutRevision, RegFilter, RegRenewal, Registration,
    RegistrationInfo, Resolve, Retention, Revision, RevisionMeta, RevisionNumber, RevisionWrite,
    SamplerLease, Seq, SessionId, StoredResult, StreamItem, StreamRef, StreamState, SweepKind,
    Transition, WaitAnswer, WaitEntry, WrappedDek, check_wait_batch,
};
use ostrel_backend::types::{
    AdmissionPeek, AnchorOpening, AnchorOwner, AnchoredClaim, ClaimAnchor, ClosureOwner,
    Confirmation, CreditDecision, CreditTaken, Fence, GatedClaim, GatedDispatch, GroupRoom,
    OpsClosing, PlacedAdmission, Placement, QuotaReservation, ReservationRequestId, Reserved,
    SlotHold, SlotHoldCursor,
};
use ostrel_backend::{Backend, BackendError, Clock, Result, ShardableBackend};
use ostrel_gateway_proto::identifiers::{
    AttemptRef, CallId, ContractPackage, GroupName, OpId, RegId,
};
use ostrel_gateway_proto::ostrel::gateway::v1::BranchResult;
use ostrel_values::{DekId, NodeId, Ts};

use crate::error::MemoryBackendError;
use crate::state::{ClaimIdReused, RecordKey, State, expires_at, node_lease};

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
    /// A Backend without state whose time comes from `clock`, keeping what [`Retention::default`] says.
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            state: Mutex::new(State::default()),
        }
    }

    /// The same Backend keeping what `retention` says.
    #[must_use]
    pub fn with_retention(mut self, retention: Retention) -> Self {
        let state = self.state.get_mut().unwrap_or_else(PoisonError::into_inner);
        state.audit.keep_for(retention.audit);
        state.contracts.keep(retention);
        self
    }

    /// Loses the record of `call_id` and nothing else, as a failover that lost its write would. For tests that
    /// need a call that is gone where other records still name it.
    ///
    /// # Errors
    ///
    /// When the state is unusable after a panic.
    #[doc(hidden)]
    pub fn lose_call(&self, call_id: &CallId) -> Result<()> {
        self.lock()?.lose_call(call_id);
        Ok(())
    }

    /// A transition that panicked while holding the lock may have left the state half-changed, so the state is
    /// unusable from then on rather than recovered.
    fn lock(&self) -> Result<MutexGuard<'_, State>> {
        self.state
            .lock()
            .map_err(|_poisoned| MemoryBackendError::StatePoisoned.into())
    }

    /// The state, locked, and Backend time for the transition about to run on it.
    fn lock_at_now(&self) -> Result<(MutexGuard<'_, State>, Ts)> {
        let mut state = self.lock()?;
        let now = state.time.observe(self.clock.now());
        Ok((state, now))
    }
}

/// The deletion as one step of the shard: whoever calls it holds the lock and has read the one time it decides at.
fn delete_in(
    state: &mut State,
    now: Ts,
    package: &ContractPackage,
    expect_seq: Seq,
    ops: &BTreeSet<OpId>,
) -> Result<ContractDeletion> {
    let deletion = state.contracts.delete(package, expect_seq, || {
        let calls = state.calls.in_flight_by_op(now);
        ops.iter()
            .filter(|op| calls.contains_key(*op) || state.membership.serves(op, now))
            .cloned()
            .collect()
    })?;
    if let ContractDeletion::Decided(put) = &deletion {
        publish_contract_change(state, *put);
    }
    Ok(deletion)
}

/// Publishes `ContractsChanged` when a contract write or deletion advanced the sequence.
fn publish_contract_change(state: &mut State, put: PutRevision) {
    match put {
        PutRevision::Written { seq, .. } => state
            .notifications
            .publish(&Channel::Contracts, &Event::ContractsChanged { seq }),
        PutRevision::Unchanged { .. } | PutRevision::SeqMismatch { .. } => {}
    }
}

fn publish_membership_change(state: &mut State, ops: Vec<OpId>) {
    for op in ops {
        state
            .notifications
            .publish(&Channel::Membership, &Event::MembershipChanged { op });
    }
}

/// A batch of claimed entries or swept records holds at least one.
fn positive_batch(batch: u32, what: &str) -> Result<NonZeroU32> {
    NonZeroU32::new(batch).ok_or_else(|| BackendError::Invalid {
        detail: format!("{what} needs a batch of at least one"),
    })
}

#[async_trait::async_trait]
impl Backend for MemoryBackend {
    fn capabilities(&self) -> &Capabilities {
        &CAPABILITIES
    }

    async fn now(&self) -> Result<Ts> {
        let (_state, now) = self.lock_at_now()?;
        Ok(now)
    }

    async fn layout_version(&self) -> Result<Option<u32>> {
        Ok(self.lock()?.layout.version())
    }

    async fn migrate(&self, to: u32) -> Result<()> {
        Ok(self.lock()?.layout.migrate(to)?)
    }

    async fn put_revision(&self, w: RevisionWrite, expect_seq: Seq) -> Result<PutRevision> {
        let (mut state, now) = self.lock_at_now()?;
        let put = state.contracts.put_revision(w, expect_seq, now)?;
        publish_contract_change(&mut state, put);
        Ok(put)
    }

    async fn delete_contract(
        &self,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(delete_in(&mut state, now, package, expect_seq, ops)?)
    }

    async fn contracts(&self, since: Seq) -> Result<ContractChanges> {
        Ok(self.lock()?.contracts.changes(since))
    }

    async fn revision(
        &self,
        package: &ContractPackage,
        rev: RevisionNumber,
    ) -> Result<Option<Revision>> {
        Ok(self.lock()?.contracts.revision(package, rev))
    }

    async fn revisions(&self, package: &ContractPackage) -> Result<Vec<RevisionMeta>> {
        Ok(self.lock()?.contracts.revisions(package))
    }

    async fn node_heartbeat(&self, node: &NodeInfo, ttl: Duration) -> Result<()> {
        let (mut state, now) = self.lock_at_now()?;
        let lease_ends = expires_at(now, ttl)?;
        state.nodes.heartbeat(node.clone(), lease_ends);
        state.expiry.schedule(node_lease(node.node_id), lease_ends);
        Ok(())
    }

    async fn node_leave(&self, node_id: &NodeId) -> Result<()> {
        let (mut state, now) = self.lock_at_now()?;
        state.nodes.leave(node_id);
        let lease = node_lease(*node_id);
        state.expiry.bring_forward(lease.kind(), lease.id(), now);
        Ok(())
    }

    async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        let (state, now) = self.lock_at_now()?;
        Ok(state.nodes.live(now))
    }

    async fn acquire_sampler(&self, node: &NodeId, ttl: Duration) -> Result<SamplerLease> {
        let (mut state, now) = self.lock_at_now()?;
        let lease_ends = expires_at(now, ttl)?;
        Ok(state.sampler.acquire(*node, now, lease_ends))
    }

    async fn release_sampler(&self, node: &NodeId) -> Result<()> {
        self.lock()?.sampler.release(node);
        Ok(())
    }

    async fn cluster_counts(&self) -> Result<ClusterCounts> {
        let (state, now) = self.lock_at_now()?;
        let (registrations, free_credits) = state.membership.live_counts(now);
        Ok(ClusterCounts {
            calls_in_flight: state.calls.in_flight_by_op(now),
            queue_depth: state.queues.depths(),
            registrations,
            free_credits,
        })
    }

    async fn register(&self, r: Registration) -> Result<RegId> {
        let (mut state, now) = self.lock_at_now()?;
        let reg_id = r.reg_id;
        let ops = r.ops.clone();
        state.membership.register(r, now)?;
        publish_membership_change(&mut state, ops);
        Ok(reg_id)
    }

    async fn renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.membership.renew(session, regs, now)?)
    }

    async fn deregister(&self, reg_id: &RegId) -> Result<Deregistration> {
        let (mut state, now) = self.lock_at_now()?;
        let removed = state.membership.deregister(reg_id, now);
        let answer = if removed.is_some() {
            Deregistration::Removed
        } else {
            Deregistration::Absent
        };
        publish_membership_change(&mut state, removed.unwrap_or_default());
        Ok(answer)
    }

    async fn members(&self, op: &OpId, asker: &NodeId) -> Result<Vec<GroupInfo>> {
        let (state, now) = self.lock_at_now()?;
        let mut groups = state.membership.members(op, asker, now);
        for info in &mut groups {
            info.running_attempts = state.places.leased(op, &info.group, now, |held| {
                state.calls.holds_group_place(held, now)
            }) as u64;
        }
        Ok(groups)
    }

    async fn registrations(&self, f: RegFilter, page: Page) -> Result<Paged<RegistrationInfo>> {
        let (state, now) = self.lock_at_now()?;
        Ok(state.membership.registrations(&f, &page, now)?)
    }

    async fn admit(&self, c: NewCall) -> Result<Admission> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.admit(c, now)?)
    }

    async fn wait(&self, entries: &[WaitEntry]) -> Result<Vec<WaitAnswer>> {
        check_wait_batch(entries)?;
        let (mut state, now) = self.lock_at_now()?;
        entries
            .iter()
            .map(|entry| Ok(state.wait_entry(entry, now)?))
            .collect()
    }

    async fn dispatch(&self, call: &CallId, d: DispatchSpec) -> Result<Transition> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.dispatch(call, &d, now)?)
    }

    async fn dispatch_and_claim(
        &self,
        call: &CallId,
        d: DispatchSpec,
        claim: LocalClaim,
    ) -> Result<DispatchedClaim> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.dispatch_and_claim(call, &d, &claim, now)?)
    }

    async fn claim_invocations(&self, c: ClaimRequest) -> Result<Claimed> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.claim(c, now)?)
    }

    async fn complete(&self, a: &AttemptRef, r: AttemptResult, next: Next) -> Result<Completion> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.complete(a, r, &next, now)?)
    }

    async fn resolve(&self, r: Resolve) -> Result<Transition> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.resolve(&r, now)?)
    }

    async fn progress(&self, p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.progress(p, now)?)
    }

    async fn cancel(&self, s: CallSelector, c: CancelRequest) -> Result<CancelResult> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.cancel(&s, c, now)?)
    }

    async fn call(&self, id: &CallId) -> Result<Option<CallRecord>> {
        let (state, now) = self.lock_at_now()?;
        Ok(state.calls.record(id, now))
    }

    async fn call_status(&self, id: &CallId) -> Result<Option<CallStatus>> {
        let (state, now) = self.lock_at_now()?;
        Ok(state
            .calls
            .record(id, now)
            .map(|record| CallStatus::of_record(&record)))
    }

    async fn calls(&self, f: CallFilter, page: Page) -> Result<Paged<CallSummary>> {
        let (state, now) = self.lock_at_now()?;
        Ok(state.calls.list(&f, &page, now)?)
    }

    async fn result(&self, id: &CallId) -> Result<Option<StoredResult>> {
        let (state, now) = self.lock_at_now()?;
        Ok(state.calls.result(id, now))
    }

    async fn branch_results(
        &self,
        id: &CallId,
        excluded: &BTreeSet<String>,
    ) -> Result<Option<Vec<BranchResult>>> {
        let (state, now) = self.lock_at_now()?;
        Ok(state.calls.branch_results(id, excluded, now))
    }

    async fn dedup_record(&self, op: &OpId, scope: &str, key: &str) -> Result<Option<DedupRecord>> {
        let (state, now) = self.lock_at_now()?;
        Ok(state
            .dedup
            .record(&RecordKey::named(op, scope, key), now, |held| {
                state.calls.live(held, now).is_some()
            }))
    }

    async fn grant(&self, s: &StreamRef, granted_seq: u64, granted_bytes: u64) -> Result<()> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.grant_stream(s, granted_seq, granted_bytes, now)?)
    }

    async fn stream_state(&self, s: &StreamRef) -> Result<StreamState> {
        let (state, now) = self.lock_at_now()?;
        Ok(state.stream_state(s, now)?)
    }

    async fn append(&self, s: &StreamRef, item: StreamItem) -> Result<AppendResult> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.append_stream(s, item, now)?)
    }

    async fn read(&self, s: &StreamRef, from_seq: u64, max: u32) -> Result<Vec<StreamItem>> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.read_stream(s, from_seq, max, now)?)
    }

    async fn streaming_calls_of(&self, node_id: &NodeId) -> Result<Vec<CallId>> {
        let (state, now) = self.lock_at_now()?;
        Ok(state.calls.streaming_calls_of(&node_id.to_string(), now))
    }

    async fn claim_expired(
        &self,
        claim_id: ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        let batch = positive_batch(batch, "a claim of expired entries")?;
        let (mut state, now) = self.lock_at_now()?;
        let hidden_until = expires_at(now, claim_ttl)?;
        state
            .expiry
            .claim(claim_id, kind, now, batch, claim_ttl, hidden_until)
            .map_err(|ClaimIdReused| BackendError::Invalid {
                detail: "a claim id was sent again with another batch or claim ttl".to_owned(),
            })
    }

    async fn release_expired(&self, kind: ExpiryKind, claim_id: &ClaimId) -> Result<()> {
        let (mut state, now) = self.lock_at_now()?;
        state.expiry.release(kind, claim_id, now);
        Ok(())
    }

    async fn ack_expired(
        &self,
        kind: ExpiryKind,
        claim_id: &ClaimId,
        ids: &[ExpiryId],
    ) -> Result<()> {
        self.lock()?.expiry.ack(kind, claim_id, ids);
        Ok(())
    }

    async fn sweep(&self, kind: SweepKind, batch: u32) -> Result<u64> {
        let batch = positive_batch(batch, "a sweep")?;
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.sweep(kind, batch, now))
    }

    async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream> {
        Ok(self.lock()?.notifications.subscribe(channels)?)
    }

    async fn unsubscribe(&self, channels: &[Channel]) -> Result<()> {
        Ok(self.lock()?.notifications.unsubscribe(channels)?)
    }

    async fn notify(&self, channel: Channel, event: Event) -> Result<()> {
        Ok(self.lock()?.notifications.notify(&channel, &event)?)
    }

    async fn put_dek(&self, dek: WrappedDek) -> Result<()> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.deks.put(dek, now)?)
    }

    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>> {
        let (state, now) = self.lock_at_now()?;
        Ok(state.deks.get(id, now))
    }

    async fn append_audit(&self, e: AuditEvent) -> Result<()> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.audit.append(e, now)?)
    }

    async fn audit(&self, f: AuditFilter, page: Page) -> Result<Paged<AuditEvent>> {
        let (state, now) = self.lock_at_now()?;
        Ok(state.audit.list(&f, &page, now)?)
    }
}

#[async_trait::async_trait]
impl ShardableBackend for MemoryBackend {
    async fn reserve_quota(&self, r: QuotaReservation) -> Result<Reserved> {
        let (mut state, now) = self.lock_at_now()?;
        let State {
            reservations,
            quotas,
            ..
        } = &mut *state;
        reservations
            .reserve(quotas, &r, now)
            .map_err(|error| BackendError::Invalid {
                detail: format!("the lease of the reservation is unusable: {error}"),
            })
    }

    async fn confirm_quota(&self, key_hash: [u8; 32], holder: &CallId) -> Result<Confirmation> {
        Ok(self.lock()?.reservations.confirm(&key_hash, holder))
    }

    async fn release_quota(
        &self,
        key_hash: [u8; 32],
        holder: &CallId,
        request: &ReservationRequestId,
    ) -> Result<bool> {
        let mut state = self.lock()?;
        let State {
            reservations,
            quotas,
            ..
        } = &mut *state;
        Ok(reservations.release(quotas, &key_hash, holder, request))
    }

    async fn free_place(&self, key_hash: [u8; 32], holder: &CallId) -> Result<bool> {
        let mut state = self.lock()?;
        let State {
            reservations,
            quotas,
            ..
        } = &mut *state;
        Ok(reservations.free(quotas, &key_hash, holder))
    }

    async fn slot_holds(&self, after: Option<SlotHoldCursor>, batch: u32) -> Result<Vec<SlotHold>> {
        let (state, now) = self.lock_at_now()?;
        Ok(state
            .reservations
            .slot_holds(after, usize::try_from(batch).unwrap_or(usize::MAX), now))
    }

    async fn peek_admission(&self, c: &NewCall) -> Result<AdmissionPeek> {
        let (state, now) = self.lock_at_now()?;
        Ok(state.peek_admission(c, now)?)
    }

    async fn admit_placed(&self, c: NewCall, placement: Placement) -> Result<PlacedAdmission> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.admit_placed(c, placement, now)?)
    }

    async fn close_ops(
        &self,
        owner: &ClosureOwner,
        ops: &BTreeSet<OpId>,
        lease: Duration,
    ) -> Result<OpsClosing> {
        let (mut state, now) = self.lock_at_now()?;
        let lease_ends_at = expires_at(now, lease).map_err(|error| BackendError::Invalid {
            detail: format!("the lease of the closure is unusable: {error}"),
        })?;
        Ok(state
            .op_closures
            .close(owner, ops.iter().cloned(), lease_ends_at, now))
    }

    async fn ops_closed_for(&self, owner: &ClosureOwner, ops: &BTreeSet<OpId>) -> Result<bool> {
        let (state, now) = self.lock_at_now()?;
        Ok(state
            .op_closures
            .is_closed_for(owner, ops.iter().cloned(), now))
    }

    async fn reclaim_ops(&self, package: &ContractPackage, ops: &BTreeSet<OpId>) -> Result<bool> {
        let mut state = self.lock()?;
        if state.contracts.revisions(package).is_empty() {
            return Ok(false);
        }
        state.op_closures.clear(ops.iter().cloned());
        Ok(true)
    }

    async fn clear_lapsed_op_closures(&self, ops: &BTreeSet<OpId>) -> Result<()> {
        let (mut state, now) = self.lock_at_now()?;
        state.op_closures.clear_lapsed(ops.iter().cloned(), now);
        Ok(())
    }

    async fn delete_contract_closed(
        &self,
        owner: &ClosureOwner,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        let (mut state, now) = self.lock_at_now()?;
        if !state
            .op_closures
            .is_closed_for(owner, ops.iter().cloned(), now)
        {
            return Err(BackendError::NotExecuted {
                source: "the closure of the ops did not last until the write of the deletion"
                    .into(),
            });
        }
        delete_in(&mut state, now, package, expect_seq, ops)
    }

    async fn reopen_ops(&self, owner: &ClosureOwner, ops: &BTreeSet<OpId>) -> Result<()> {
        self.lock()?.op_closures.reopen(owner, ops.iter().cloned());
        Ok(())
    }

    async fn fence_admission(&self, call_id: &CallId, retention: Duration) -> Result<Fence> {
        let (mut state, now) = self.lock_at_now()?;
        state
            .fence_admission(call_id, retention, now)
            .map_err(|error| BackendError::Invalid {
                detail: format!("the retention of the fence is unusable: {error}"),
            })
    }

    async fn take_credit(
        &self,
        reg_id: &RegId,
        session: &SessionId,
        claim_id: &ClaimId,
    ) -> Result<CreditTaken> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.membership.take_credit(reg_id, session, claim_id, now))
    }

    async fn give_credit(&self, reg_id: &RegId, claim_id: &ClaimId) -> Result<()> {
        self.lock()?.membership.give_credit(reg_id, claim_id);
        Ok(())
    }

    async fn settle_credits(
        &self,
        reg_id: &RegId,
        claim_id: &ClaimId,
        invocations: u32,
    ) -> Result<()> {
        self.lock()?
            .membership
            .settle(reg_id, claim_id, invocations);
        Ok(())
    }

    async fn spend_credits(
        &self,
        reg_id: &RegId,
        claim_id: &ClaimId,
        invocations: u32,
    ) -> Result<()> {
        self.lock()?.membership.spend(reg_id, claim_id, invocations);
        Ok(())
    }

    async fn free_credits(&self, reg_ids: &[RegId]) -> Result<Vec<u32>> {
        let (state, now) = self.lock_at_now()?;
        Ok(reg_ids
            .iter()
            .map(|reg_id| state.membership.free_credits_of(reg_id, now))
            .collect())
    }

    async fn dispatch_and_claim_gated(
        &self,
        call: &CallId,
        d: DispatchSpec,
        claim: LocalClaim,
        credit: Option<CreditDecision>,
        room: &GroupRoom,
    ) -> Result<GatedDispatch> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.dispatch_and_claim_gated(call, &d, &claim, credit, Some(&room.at(now)), now)?)
    }

    async fn claim_invocations_gated(
        &self,
        c: ClaimRequest,
        room: &GroupRoom,
    ) -> Result<GatedClaim> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.claim_gated(c, Some(&room.at(now)), now)?)
    }

    async fn group_running(&self, op: &OpId, group: &GroupName) -> Result<u32> {
        let (state, now) = self.lock_at_now()?;
        let running = state
            .places
            .running(op, group, |held| state.calls.holds_group_place(held, now));
        Ok(u32::try_from(running).unwrap_or(u32::MAX))
    }

    async fn lock_group(
        &self,
        op: &OpId,
        group: &GroupName,
        holder: &ClaimId,
        lease: Duration,
    ) -> Result<bool> {
        let (mut state, now) = self.lock_at_now()?;
        let lapses_at = expires_at(now, lease).map_err(|error| BackendError::Invalid {
            detail: format!("the lease of the group lock is unusable: {error}"),
        })?;
        Ok(state.group_locks.lock(op, group, holder, lapses_at, now))
    }

    async fn unlock_group(&self, op: &OpId, group: &GroupName, holder: &ClaimId) -> Result<()> {
        self.lock()?.group_locks.unlock(op, group, holder);
        Ok(())
    }

    async fn open_claim_anchor(
        &self,
        claim: &AnchoredClaim,
        owner: &AnchorOwner,
        lease: Duration,
        retention: Duration,
    ) -> Result<AnchorOpening> {
        let (mut state, now) = self.lock_at_now()?;
        let lease_ends_at = anchor_end(now, lease)?;
        let ends_at = anchor_end(now, retention)?;
        Ok(state
            .claim_anchors
            .open(claim, owner, lease_ends_at, ends_at, now))
    }

    async fn settle_claim_anchor(
        &self,
        claim: &AnchoredClaim,
        owner: &AnchorOwner,
        to: ClaimAnchor,
        retention: Duration,
    ) -> Result<()> {
        let (mut state, now) = self.lock_at_now()?;
        let ends_at = anchor_end(now, retention)?;
        state.claim_anchors.settle(claim, owner, to, ends_at, now);
        Ok(())
    }

    async fn replay_claim(&self, c: &ClaimRequest) -> Result<Option<Claimed>> {
        let (mut state, now) = self.lock_at_now()?;
        Ok(state.replay_of(c, now)?)
    }

    async fn replay_expired(
        &self,
        claim_id: &ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Option<Vec<Expired>>> {
        let batch = positive_batch(batch, "a claim of expired entries")?;
        let (mut state, now) = self.lock_at_now()?;
        state
            .expiry
            .replay(claim_id, kind, now, batch, claim_ttl)
            .map_err(|ClaimIdReused| BackendError::Invalid {
                detail: "a claim id was sent again with another batch or claim ttl".to_owned(),
            })
    }
}

fn anchor_end(now: Ts, retention: Duration) -> Result<Ts> {
    expires_at(now, retention).map_err(|error| BackendError::Invalid {
        detail: format!("the retention or lease of the claim anchor is unusable: {error}"),
    })
}

#[cfg(test)]
#[path = "backend_test.rs"]
mod backend_test;
