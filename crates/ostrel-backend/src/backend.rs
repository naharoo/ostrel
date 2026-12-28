use std::collections::BTreeSet;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, ContractPackage, OpId, RegId};
use ostrel_values::{DekId, NodeId, Ts};

use ostrel_gateway_proto::ostrel::gateway::v1::BranchResult;

use crate::Result;
use crate::types::{
    Admission, AdmissionPeek, AppendResult, AttemptProgress, AttemptResult, AttemptState, AuditEvent, AuditFilter,
    CallFilter, CallRecord, CallSelector, CallStatus, CallSummary, CancelRequest, CancelResult,
    Capabilities, Channel, ClaimId, ClaimRequest, Claimed, ClusterCounts, Completion,
    ContractChanges, ContractDeletion, DedupRecord, Deregistration, DispatchSpec, DispatchedClaim,
    Event, EventStream, Expired, ExpiryId, ExpiryKind, GroupInfo, LeaseState, LocalClaim, NewCall,
    Next, NodeInfo, Page, Paged, PutRevision, QuotaReservation, RegFilter, RegRenewal, Registration,
    RegistrationInfo, Reserved, Resolve, Revision, RevisionMeta, RevisionNumber, RevisionWrite, SamplerLease, SlotHold,
    Seq, SessionId, StoredResult, StreamItem, StreamRef, StreamState, SweepKind, Transition,
    WaitAnswer, WaitEntry, WrappedDek,
};
#[cfg(doc)]
use crate::types::{Made, Moved, check_wait_batch};

/// How long a claim is replayed by its claim id after it was made: a repeat of the claim within it returns the
/// same invocations, and after it the claim id is a new claim. A node that does not know whether its claim was
/// applied repeats it only within this window.
pub const CLAIM_REPLAY_WINDOW: Duration = Duration::from_secs(60);

/// How many entries of one queue a claim passes over, skipped or deleted as stale, before it stops and says so.
/// An entry a claim takes is never counted. The Backend keeps no position of a claim: where a claim that stopped
/// left each queue is in its answer's continuation, which the next claim of the same loop carries.
pub const CLAIM_PASS_BOUND: u32 = 256;

/// The port to the Backend, which holds all state shared by the nodes of a cluster.
///
/// Every method is one atomic state transition. The core owns policy and passes its decisions in (`Next`);
/// the Backend owns state and applies a decision only while its preconditions still hold. Methods a node may
/// retry after a timeout are idempotent. Every comparison against an expiry, deadline, lease or quota window
/// uses Backend time, and every read treats a record whose `expires_at` has passed as absent.
///
/// A transition's answer says what it made: whether this request made the change or found it made already by an
/// earlier send of the same request ([`Made`]), and the states the call and its attempts left and entered
/// ([`Moved`]), so an observer counts outcomes without reading the call back.
///
/// A failed call returns a [`crate::BackendError`]; results the spec defines, such as `SeqMismatch` or `Stale`, are
/// values, not errors.
#[async_trait::async_trait]
pub trait Backend: Send + Sync + 'static {
    fn capabilities(&self) -> &Capabilities;
    /// Backend time; non-decreasing.
    async fn now(&self) -> Result<Ts>;
    /// `None` before the first `migrate`.
    async fn layout_version(&self) -> Result<Option<u32>>;
    /// Idempotent.
    async fn migrate(&self, to: u32) -> Result<()>;

    async fn put_revision(&self, w: RevisionWrite, expect_seq: Seq) -> Result<PutRevision>;
    /// Deletes every revision of `package` at the change sequence the caller expected, once none of `ops` is in
    /// use, in one step: an op is in use while a registration with a live lease serves it or a call of it is not
    /// terminal, and a registration or a call admitted while the deletion runs is either seen by the check or
    /// comes after the deletion. `ops` is every op of every revision the caller read, so a sequence that moved
    /// since it read them is a mismatch, which is answered before use is looked at, as is a contract that was
    /// deleted already ([`PutRevision::Unchanged`]) whatever its ops' use. An unknown package is `Invalid`.
    async fn delete_contract(
        &self,
        package: &ContractPackage,
        expect_seq: Seq,
        ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion>;
    /// The latest state of every contract changed after `since`.
    async fn contracts(&self, since: Seq) -> Result<ContractChanges>;
    async fn revision(
        &self,
        package: &ContractPackage,
        rev: RevisionNumber,
    ) -> Result<Option<Revision>>;
    async fn revisions(&self, package: &ContractPackage) -> Result<Vec<RevisionMeta>>;

    /// Upserts the node and its `NodeLease` expiry entry.
    async fn node_heartbeat(&self, node: &NodeInfo, ttl: Duration) -> Result<()>;
    async fn node_leave(&self, node_id: &NodeId) -> Result<()>;
    async fn nodes(&self) -> Result<Vec<NodeInfo>>;
    /// Takes the sampler lease for `node` for `ttl`, or renews it if `node` holds it. Atomic: the lease is
    /// granted when it is free or its end has come (Backend time), renewed by its holder, and never taken from a
    /// holder whose lease is live, which answers [`SamplerLease::HeldBy`] with the holder. A `ttl` the Backend
    /// cannot represent is `Invalid`, as for `node_heartbeat`.
    async fn acquire_sampler(&self, node: &NodeId, ttl: Duration) -> Result<SamplerLease>;
    /// Gives up the sampler lease if `node` holds it, so that the next request takes it at once. Changes nothing
    /// for a node that does not hold it.
    async fn release_sampler(&self, node: &NodeId) -> Result<()>;
    /// The counts of the cluster that the sampled gauges report, read in one step so that they describe one
    /// instant. An expired record is absent, as for every read. An adapter that keeps calls outside the process
    /// answers from bookkeeping it keeps for the purpose, and never walks every call that exists per read; one
    /// that keeps them in the process may walk what it stores. A read may repair that bookkeeping, so it is not
    /// a read of a replica.
    async fn cluster_counts(&self) -> Result<ClusterCounts>;

    /// Idempotent by `r.reg_id`; registering again re-binds the registration to its new Session and node. A live
    /// registration belongs to `r.client_id`: another client naming its `reg_id` is a [`crate::BackendError::Conflict`],
    /// and an empty `client_id` is [`crate::BackendError::Invalid`].
    async fn register(&self, r: Registration) -> Result<RegId>;
    /// One lease state per renewal, in order.
    async fn renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>>;
    /// Removes the registration, whether it is live or its lease has ended, and says whether a live one was
    /// removed: a second removal of the same registration, or one of an unknown id, is [`Deregistration::Absent`].
    async fn deregister(&self, reg_id: &RegId) -> Result<Deregistration>;
    /// The live membership of `op` by group, with the slice of it that belongs to `asker`: its live registrations
    /// and their advertised credits. A node that holds none, or is unknown, is answered an empty slice.
    async fn members(&self, op: &OpId, asker: &NodeId) -> Result<Vec<GroupInfo>>;
    async fn registrations(&self, f: RegFilter, page: Page) -> Result<Paged<RegistrationInfo>>;

    /// Atomically: EXACT quotas, dedup claim, call record (`ADMITTED`), `CallDeadline` and `Dispatch` expiry
    /// entries. Idempotent by `c.call_id`.
    async fn admit(&self, c: NewCall) -> Result<Admission>;
    /// For each entry, in order: `ADMITTED` → `WAITING`, or re-schedules a `WAITING` call; its `Wait` expiry is
    /// at `recheck_at.unwrap_or(until)`. Each entry is its own atomic step on the state it finds, and its answer
    /// is the state after that step. See [`check_wait_batch`] for the batches refused.
    async fn wait(&self, entries: &[WaitEntry]) -> Result<Vec<WaitAnswer>>;
    /// A `wait` of one call.
    ///
    /// # Errors
    ///
    /// Those of `wait`, and [`crate::BackendError::Invalid`] where the end of the wait is after the call's deadline.
    async fn wait_one(
        &self,
        call: &CallId,
        until: Ts,
        recheck_at: Option<Ts>,
    ) -> Result<Transition> {
        let entry = WaitEntry {
            call: *call,
            until,
            recheck_at,
        };
        let mut answers = self.wait(std::slice::from_ref(&entry)).await?;
        let (Some(answer), None) = (answers.pop(), answers.pop()) else {
            return Err(crate::BackendError::Internal {
                source: "a wait of one entry was not answered with one answer".into(),
            });
        };
        match answer {
            WaitAnswer::Applied(moved) => Ok(Transition::Applied(moved)),
            WaitAnswer::Stale { .. } => Ok(Transition::Stale),
            WaitAnswer::BeyondDeadline { deadline } => Err(crate::BackendError::Invalid {
                detail: format!(
                    "the wait of call {call} ends at {until}, after its deadline {deadline}"
                ),
            }),
        }
    }
    /// Enqueues the invocation(s) of the target branch(es) → `QUEUED`; precondition-checked per branch.
    async fn dispatch(&self, call: &CallId, d: DispatchSpec) -> Result<Transition>;
    /// Claims eligible queued invocations for a registration → `RUNNING`. Idempotent by `c.claim_id`: a replay
    /// returns the same answer, continuation included, and the request's continuation is part of the claim's
    /// identity. A claim reads each queue from its head, or from where `c.continuation` left it, and passes over
    /// at most [`CLAIM_PASS_BOUND`] entries of each; the answer carries a continuation when it stopped at that
    /// bound, so that more may be claimable. A continuation that is garbled, or was handed out for another
    /// registration, is `Invalid` and nothing is written.
    async fn claim_invocations(&self, c: ClaimRequest) -> Result<Claimed>;
    /// `dispatch` of a unicast call to the group of the registration `claim` names, and the claim of that one
    /// invocation for the registration, in one atomic step, for a registration on the asking node. It leaves
    /// what a `dispatch` followed by a `claim_invocations` leaves (the attempt, its lease and timers, the
    /// credit used, `group_max_in_flight` held) and publishes no queue notification. Idempotent by
    /// `claim.claim_id` as `claim_invocations` is.
    ///
    /// It claims only while all hold, decided inside the step on the state it reads: the call is `ADMITTED`, the
    /// registration is live for the Session named, it has a free credit, its group has room under the call's
    /// limit, the call's queue expiry has not come, the invocation is not one the registration is kept from, and no
    /// older invocation the registration may claim, of any op it serves, waits in the group's queue or the
    /// unassigned queue, so nothing jumps a queue. Otherwise it applies a plain `dispatch` and says why in
    /// [`DispatchedClaim::Dispatched`]. A target that is not a unicast call's own group, a group or an op that
    /// is not the registration's (whenever the Backend still holds the registration, whatever the call's state),
    /// a queue expiry the Backend cannot represent or a lease it cannot represent is `Invalid` and writes
    /// nothing, also as a repeat; a claim id that was used by `claim_invocations`, or for another claim, is a
    /// `Conflict`. A repeat of a claimed step answers the invocation as found made, whatever became of the call.
    async fn dispatch_and_claim(
        &self,
        call: &CallId,
        d: DispatchSpec,
        claim: LocalClaim,
    ) -> Result<DispatchedClaim>;
    /// Records a responder's result under the first-wins and attempt-currency rules; `next` applies when the
    /// result is a non-final outcome of the current attempt. An exact replay returns the original completion.
    async fn complete(&self, a: &AttemptRef, r: AttemptResult, next: Next) -> Result<Completion>;
    /// Applies a node- or reaper-produced outcome; `Stale` when its target has moved on.
    async fn resolve(&self, r: Resolve) -> Result<Transition>;
    /// Renews attempt leases, records progress reports and re-homes attempts; one state per entry, in order.
    async fn progress(&self, p: &[AttemptProgress]) -> Result<Vec<AttemptState>>;
    async fn cancel(&self, s: CallSelector, c: CancelRequest) -> Result<CancelResult>;
    async fn call(&self, id: &CallId) -> Result<Option<CallRecord>>;
    /// What a party waiting on a call reads of it: the [`CallStatus`] the record projects to, and no more than
    /// the facts of it that a wait needs, so an adapter reads and sends little. `None` for a call that is
    /// unknown or has expired, as [`Self::call`] answers.
    async fn call_status(&self, id: &CallId) -> Result<Option<CallStatus>>;
    async fn calls(&self, f: CallFilter, page: Page) -> Result<Paged<CallSummary>>;
    async fn result(&self, id: &CallId) -> Result<Option<StoredResult>>;
    /// The results of a Broadcast's branches as they stand, readable while the call runs: before the decision the
    /// branches that are terminal, each with its outcome and, for an `OK`, its response, in the order of the
    /// dispatch; once the outcome is decided the snapshot it fixed, with every branch, which a branch result that
    /// arrives later does not change. Empty for a call that is not a dispatched Broadcast; `None` for a call that
    /// is unknown or has expired.
    ///
    /// The groups in `excluded` are left out of the answer, whatever their state: a reader names the groups it
    /// already has so that a read on which nothing new ended returns no response. A group the call does not
    /// have is ignored, and the groups left keep their order, so the excluded ones added back make the whole.
    async fn branch_results(
        &self,
        id: &CallId,
        excluded: &BTreeSet<String>,
    ) -> Result<Option<Vec<BranchResult>>>;
    async fn dedup_record(&self, op: &OpId, scope: &str, key: &str) -> Result<Option<DedupRecord>>;

    /// Raises the grant to the given cumulative values; never lowers it: each value becomes the larger of the
    /// stored one and the given one, independently. Publishes `StreamActivity` on `Call(call_id)` every time, a
    /// grant that raises nothing as well. A call that ended keeps its grant: the grant is `Ok`, changes nothing
    /// and publishes nothing. `Invalid` for a call that is unknown, is not a streaming call or has no such
    /// channel (a request-stream has no `up`, a stream-request no `down`).
    async fn grant(&self, s: &StreamRef, granted_seq: u64, granted_bytes: u64) -> Result<()>;
    /// What the channel holds, as a channel nothing touched does for one that took nothing; `Invalid` as `grant`.
    async fn stream_state(&self, s: &StreamRef) -> Result<StreamState>;
    /// Takes the entry if its call has not ended, its channel is open, its seq is the last plus one and, for an
    /// item, the grant covers it: `Ok`. The last entry sent again is `Duplicate` and any other seq `SeqConflict`,
    /// whatever the credit; an end marker needs none; a call that ended and any other entry of a closed channel is
    /// `Closed`; an item the grant does not cover is `NoCredit`. Only an entry that is taken writes, moves the
    /// call's `StreamIdle` entry and publishes `StreamActivity`. `Invalid` as `grant`.
    async fn append(&self, s: &StreamRef, item: StreamItem) -> Result<AppendResult>;
    /// Up to `max` entries from `from_seq`; may trim the entries before it (both adapters do). `Invalid` for a
    /// `from_seq` or a `max` of 0 and as `grant`.
    async fn read(&self, s: &StreamRef, from_seq: u64, max: u32) -> Result<Vec<StreamItem>>;
    /// The streaming calls that are not terminal and have a party on the node: the node holding the caller's
    /// stream, or the node an attempt is leased to now (a re-homed attempt names its new node alone), by call id,
    /// ascending. A call leaves the answer of every node in the step that makes it terminal, so what a reaper
    /// reads for a node that died drains as it ends each call.
    async fn streaming_calls_of(&self, node_id: &NodeId) -> Result<Vec<CallId>>;

    /// Returns up to `batch` due entries of `kind`, hiding each for `claim_ttl` while a reaper handles it. Idempotent
    /// by `claim_id` within `kind`, so that a reaper can repeat the claim after a lost answer and give it up: while the claim is live a replay returns the entries the claim still holds, earliest due first,
    /// and changes nothing: the hold stays where the first claim put it, so a node whose answers keep getting
    /// lost cannot hide entries for longer than one hold. An entry that was acknowledged, or was claimed by
    /// another claim after this one's hold lapsed, or was moved since, is not the claim's any more and is not
    /// returned. A claim whose hold has lapsed is no claim: its entries are due and the id claims afresh. A
    /// replay whose `batch` or `claim_ttl` differs is `Invalid` and nothing is written.
    async fn claim_expired(
        &self,
        claim_id: ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Vec<Expired>>;
    /// Gives up the live claim `claim_id` of `kind`: the entries it still holds are due for any reaper at once.
    /// A claim that is unknown, lapsed or already released changes nothing.
    async fn release_expired(&self, kind: ExpiryKind, claim_id: &ClaimId) -> Result<()>;
    /// Removes the entries of `kind` whose subject needs no action any more, for the claim `claim_id`: an entry
    /// is removed only while that claim is its holder. A claim that is not the holder (another claim took the
    /// entry after this one's hold lapsed, or a transition moved or created the entry since the claim hid it)
    /// removes nothing, and neither does an unknown id or an entry nobody claimed: all answer as `Ok`, so an
    /// acknowledgement repeated after a lost answer is harmless.
    async fn ack_expired(
        &self,
        kind: ExpiryKind,
        claim_id: &ClaimId,
        ids: &[ExpiryId],
    ) -> Result<()>;
    /// Deletes up to `batch` expired records of `kind`; returns how many, never more than `batch`. For `Dedup` that
    /// includes an `IN_FLIGHT` record whose call record is gone, as after a failover that lost it: the expired
    /// records count first and the sweep looks at no more `IN_FLIGHT` records than the batch they left, so a record
    /// of a call that lives is never deleted and a gone one may need a later sweep to be reached, and a record whose key a later call claimed holds that call and is kept.
    async fn sweep(&self, kind: SweepKind, batch: u32) -> Result<u64>;

    /// On the shard that enforces a quota of a call that another shard holds: takes the holder a place under the
    /// quota, in one atomic step on that shard's own clock. A concurrency quota is full when the places held, those
    /// confirmed and those whose lease has not lapsed, are its `max_in_flight`; a rate quota decides and consumes
    /// as `admit` does. Idempotent by holder: a holder that has its place keeps it and consumes nothing more.
    /// A place nobody confirms lapses with its lease, and a lapsed place is freed only by a [`Self::release_quota`] after
    /// the caller found the holder's call gone. A Backend that holds every call of a deployment never
    /// takes part in this and refuses it as [`crate::BackendError::Invalid`].
    async fn reserve_quota(&self, _r: QuotaReservation) -> Result<Reserved> {
        Err(not_shared("reserve_quota"))
    }
    /// Makes the place of `holder` under the quota of `key_hash` last until the call ends, or, for a rate quota,
    /// forgets that the holder's reservation can be taken back. Idempotent; a place that is not held answers `Ok`
    /// and changes nothing.
    async fn confirm_quota(&self, _key_hash: [u8; 32], _holder: &CallId) -> Result<()> {
        Err(not_shared("confirm_quota"))
    }
    /// Gives back the place of `holder` under the quota of `key_hash`: a concurrency place is freed, a rate quota
    /// returns to what it was if nobody has consumed it since. Answers whether a place was held and is gone: a place
    /// that is not held changes nothing and answers `false`, so of several callers that release one place only one
    /// is told it did.
    async fn release_quota(&self, _key_hash: [u8; 32], _holder: &CallId) -> Result<bool> {
        Err(not_shared("release_quota"))
    }

    /// Up to `batch` of the places calls of other shards hold under the concurrency quotas this shard enforces,
    /// which a sweep asks the calls' shards about.
    async fn slot_holds(&self, _batch: u32) -> Result<Vec<SlotHold>> {
        Err(not_shared("slot_holds"))
    }
    /// What admitting `c` would come to as far as a quota decides it, without admitting it: the answer a repeat of
    /// its admission gets, or that a call which lives holds its key, or neither. The shards of a sharded Backend
    /// ask it to reserve quotas for new calls only.
    async fn peek_admission(&self, _c: &NewCall) -> Result<AdmissionPeek> {
        Err(not_shared("peek_admission"))
    }
    async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream>;
    async fn unsubscribe(&self, channels: &[Channel]) -> Result<()>;
    async fn notify(&self, channel: Channel, event: Event) -> Result<()>;

    /// Idempotent by `dek.dek_id`.
    async fn put_dek(&self, dek: WrappedDek) -> Result<()>;
    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>>;
    async fn append_audit(&self, e: AuditEvent) -> Result<()>;
    async fn audit(&self, f: AuditFilter, page: Page) -> Result<Paged<AuditEvent>>;
}

fn not_shared(method: &str) -> crate::BackendError {
    crate::BackendError::Invalid {
        detail: format!("this Backend does not take part in a quota of calls it does not hold: {method}"),
    }
}

#[cfg(test)]
#[path = "backend_test.rs"]
mod backend_test;
