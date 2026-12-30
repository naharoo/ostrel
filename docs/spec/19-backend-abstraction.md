# 19. Backend abstraction

## 19.1 Design rules (normative)

1. **Semantic, atomic operations.** Each trait method performs one atomic state transition of Ostrel's state machines (call, attempt, registration, stream, dedup, quota). With more than one shard each step stays atomic on its shard, and an admission or claim that a limit or an exact quota bounds is a composition of steps on several shards (a reservation, then the step of the call's shard), each idempotent and safe to retry: a limit is never exceeded, and a crash between steps may leave the limit briefly under-admitting until the reservation lapses. Backends implement them natively (Redis Lua scripts; Postgres PL/pgSQL functions). There are no generic get/set/CAS primitives in the trait.
2. **The core owns policy; the backend owns state.** Backends never evaluate CEL, never decide retries, never compute timeouts or backoff. When a transition depends on policy, the core computes the decision and passes it in (e.g. `Next::RetryAt(ts)`), and the backend applies it only if its preconditions still hold (optimistic concurrency on attempt identity).
3. **Idempotent where retried.** Methods that nodes may retry after a timeout MUST be idempotent: repeating the same request yields the same result and no extra effect. This covers `admit` (by `call_id`: a replay returns the original `Admitted`/`Attached`/`Conflict`; a `Throttled` result changed nothing and is simply re-evaluated), `register` (by `reg_id`), `complete` (an exact replay — same attempt ref and result hash — returns the original `Completion`), `resolve` (stale-checked), `dispatch` (precondition-checked), `dispatch_and_claim` (by `claim_id`, as `claim_invocations`), `claim_invocations` (by `claim_id`: a replay within 60 s [SD] returns the same invocations), `append` (by seq + payload hash), `grant` (monotonic), `cancel`, `progress`, `put_revision`, `ack_expired`.
4. **Backend time.** Every comparison against `expires_at`, deadlines, leases or quota windows happens inside the backend using its own clock. `now()` exposes that clock to nodes. A time that is stored is stamped by the Backend from a duration, or derived from a time the same shard returned: `admit` takes the call's timeout, stamps `admitted_at` and the deadline from its own clock in one step and answers them, so that a Backend of several shards, each with a clock of its own, never compares times read from two of them.
5. **Lazy expiry for correctness.** Every read treats records whose `expires_at ≤ now` as absent. Deletion (sweeping, native TTL) is only an optimization.
6. **Active expiry via claimable expiry index.** Anything that must *cause an action* when it expires is placed in an expiry index and handled by reapers through `claim_expired` ([§19.4](19-backend-abstraction.md)).
7. **Notifications are hints.** Backends publish notifications on state changes; consumers MUST converge via polling if notifications are lost or unsupported.
8. **Capabilities degrade gracefully, never change semantics.**
9. **The conformance suite is the contract** ([§19.6](19-backend-abstraction.md)). A backend is correct iff it passes the suite.

## 19.2 Capabilities

```rust
pub struct Capabilities {
    pub native_expiry: bool,      // passive cleanup happens automatically (sweep may be infrequent)
    pub notifications: bool,      // subscribe/notify supported; else nodes poll
    pub durable: bool,            // survives process restart (memory: false)
    pub multi_node: bool,         // safe with >1 node (memory: false)
    pub max_value_bytes: u64,     // largest single stored payload
}
```

## 19.3 The trait (normative signatures; Rust)

```rust
pub struct Ts(i64);                      // backend time, unix epoch microseconds, never negative (ostrel-values)
pub struct Seq(u64);                     // global contracts change sequence: 0 before the first change, +1 per change
pub struct RevisionNumber(NonZeroU32);   // a revision's number within its contract, starting at 1

#[async_trait::async_trait]
pub trait Backend: Send + Sync + 'static {
    // ── meta ──────────────────────────────────────────────────────────────
    fn capabilities(&self) -> &Capabilities;
    async fn now(&self) -> Result<Ts>;
    async fn layout_version(&self) -> Result<Option<u32>>;
    async fn migrate(&self, to: u32) -> Result<()>;                  // idempotent

    // ── contracts (§9) ────────────────────────────────────────────────────
    async fn put_revision(&self, w: RevisionWrite, expect_seq: Seq) -> Result<PutRevision>;
        // PutRevision::Written{seq, revision} | Unchanged{revision} | SeqMismatch{current}
    async fn delete_contract(&self, package: &ContractPackage, expect_seq: Seq, ops: &BTreeSet<OpId>) -> Result<ContractDeletion>;
        // ContractDeletion::Decided(PutRevision) | InUse{ops}: the ops of every revision that a live registration serves or a call that is not terminal has, checked and deleted in one step after the sequence check [SD]
    async fn contracts(&self, since: Seq) -> Result<ContractChanges>;   // latest revisions changed after `since`
    async fn revision(&self, package: &ContractPackage, rev: RevisionNumber) -> Result<Option<Revision>>;
    async fn revisions(&self, package: &ContractPackage) -> Result<Vec<RevisionMeta>>;

    // ── nodes ─────────────────────────────────────────────────────────────
    async fn node_heartbeat(&self, node: &NodeInfo, ttl: Duration) -> Result<()>;  // upsert + NODE_LEASE expiry
    async fn node_leave(&self, node_id: &NodeId) -> Result<()>;
    async fn nodes(&self) -> Result<Vec<NodeInfo>>;
    async fn acquire_sampler(&self, node: &NodeId, ttl: Duration) -> Result<SamplerLease>;      // [SD] SamplerLease::Held | HeldBy(NodeId): one lease for the Backend, below
    async fn release_sampler(&self, node: &NodeId) -> Result<()>;                                // [SD] gives the lease up if `node` holds it
    async fn cluster_counts(&self) -> Result<ClusterCounts>;                                    // [SD] the gauges' four counts, read in one step, below

    // ── membership (§18) ──────────────────────────────────────────────────
    async fn register(&self, r: Registration) -> Result<RegId>;       // idempotent by r.reg_id; re-binds session/node
        // Registration{reg_id, client_id, session_id, node_id, group, ops, capacity, labels, lease_ttl}:
        // client_id is the client that owns the registration and is never empty (→ Invalid); only that client may
        // re-bind a live reg_id, another client naming it → Conflict, and nothing changes
    async fn renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>>;
        // RegRenewal{reg_id, advertised_credits}; LeaseState::Ok{expires_at} | Gone
    async fn deregister(&self, reg_id: &RegId) -> Result<Deregistration>;   // Removed (a live registration) | Absent [SD]
    async fn members(&self, op: &OpId, asker: &NodeId) -> Result<Vec<GroupInfo>>;    // GroupInfo{group, live_registrations, advertised_credits, running_attempts, local_registrations, local_credits}; the two local fields are the part of the first and third that the asking node's live registrations hold (a two-way split, not a breakdown by node; a node with none is answered zeros, never an error); the running attempts of the op in the group, approximate (the claim is exact) and counted from what the adapter keeps for the group, never by a round trip per attempt (the in-process adapter reads its own calls): an adapter may count an attempt whose call has ended until its lease passes, and never counts fewer than the group has, because counting one too many only costs a skipped group
    async fn registrations(&self, f: RegFilter, page: Page) -> Result<Paged<RegistrationInfo>>;

    // ── call state machine (§11–§17) ──────────────────────────────────────
    async fn admit(&self, c: NewCall) -> Result<Admission>;
        // atomic: rate quotas → dedup lookup → concurrency quotas → dedup claim, call record (ADMITTED), CallDeadline + Dispatch expiry entries;
        // nothing is written, and no quota consumed, unless every check passes (§26.2)
        // a timeout that is zero or whose deadline lies beyond MAX_BACKEND_TIME_MICROS (2^53 µs), or a group limit of zero, is Invalid
        // idempotent by c.call_id (a replay returns the original Admitted/Attached/Conflict, with the `admitted_at` and `deadline` of the first admission; Throttled is re-evaluated)
        // Admission::Admitted{call_id, made, admitted_at, deadline} | Attached{call_id, record_state, made} | Conflict{call_id, made}
        //          | Throttled{quota, retry_after}
        // `made` is Made::New for the admission this request made and Made::Replay for a call id sent again;
        // an Attached or Conflict answer is kept until the deadline of the call it answered, to be replayed
    async fn wait(&self, entries: &[WaitEntry]) -> Result<Vec<WaitAnswer>>;
        // WaitEntry{call, until, recheck_at: Option<Ts>}: one call to have wait. A batch of one to WAIT_BATCH_BOUND (128) entries,
        // answered with exactly one WaitAnswer per entry, in the order sent. Each entry is its own atomic step, made in that order,
        // so an entry sees the calls as the entries before it left them (a call named twice is a start and then a replay or a
        // re-schedule), and its answer is the state after its own step, never a snapshot taken before the batch (F484, F489):
        // ADMITTED → WAITING, or WAITING → WAITING (re-schedule, stale-checked); the call keeps `until` as its `wait_until`;
        // Wait expiry at recheck_at.unwrap_or(until); removes Dispatch entry
        // WaitAnswer::Applied(Moved) | Stale{state: Option<CallState>} (unknown or expired: none; in another state: that state, as when
        // the call completed meanwhile or another node took it over, and its `Wait` entry is neither renewed nor written, F485 to F487)
        // | BeyondDeadline{deadline} (`until` after the call's deadline; nothing changes for that entry and the others still apply, F488).
        // The same `until` and due time sent again for a waiting call is a replay (moved.made = Replay), anything else a new re-schedule,
        // also while a reaper holds the entry (F490: a batch sent again after a lost answer is answered entry by entry as the replay)
        // A batch the Backend cannot take whatever its calls is Invalid with nothing written, before any entry is made: an empty batch,
        // one of more than WAIT_BATCH_BOUND entries, an `until` beyond MAX_BACKEND_TIME_MICROS or a re-check after its `until` (F481 to F483)
        // A batch that fails while it is made, or whose answer is lost, answers no entry: any prefix of it may or may not have been made, every step is
        // replay-safe, and the caller sends the batch again (F490, F492); an expired call is answered as one that does not exist (F491)
        // [SD] The bound and the error semantics: ADR 1414
    async fn dispatch(&self, call: &CallId, d: DispatchSpec) -> Result<Transition>;
        // per-branch precondition: call not terminal/cancelled and target branch(es) ∈ {ADMITTED, WAITING, BACKOFF}
        // (the call itself may be RUNNING when retrying one broadcast branch). → QUEUED.
        // DispatchSpec{target, attempt, queue_expires_at, avoid_session, collect: Option<CollectRule>, prefer: Option<InstancePreference{labels, wait}>}
        // Invalid (nothing written): a Broadcast with no group, a group named twice, no `collect`, a quorum above
        // the number of groups, `collect` with any other target, a branch retried in another group, a branch
        // the call does not have, a unicast or unassigned target for a Broadcast call, a Broadcast or branch
        // target for a unicast call. A Broadcast dispatches once (a second is `Stale`); ADR 0108.
        // Target::Group{branch, group, span_id} | Unassigned{allowed_groups, span_id} | Broadcast{branches: Vec<BranchTarget{group, span_id}>}
        // `span_id` is the id of the span of the attempt the dispatch creates, drawn by the node (one for each group of a Broadcast):
        // the invocation carries it, the claim copies it into the attempt's record, and `BranchRecord.dispatched` lists it for every
        // attempt, claimed or not; a dispatch sent again is Stale and leaves the id of the first (ADR 0190)
        // from BACKOFF the spec's attempt MUST equal the branch's current_attempt (already advanced by
        // RetryAt/StopAndRetryAt), else the dispatch is Stale; otherwise sets current_attempt = attempt.
        // A dispatch is also Stale at or after the call's deadline by Backend time, which only the deadline handling
        // decides, and from BACKOFF before the time the retry was scheduled for (ADR 0116) [SD].
        // `prefer`: a claim by a registration whose labels lack any of `prefer.labels` (a label it lacks, or has with another value)
        // skips the invocation while it is younger than `prefer.wait` of Backend time, from its enqueue, and takes it after that like
        // any claim; a registration carrying every label claims it at once, and a claim that skips it says `passed_over`. A dispatch
        // of a Broadcast, or of a branch of one, with a `prefer` is Invalid and writes nothing; no labels is no preference [SD]; a `prefer.wait` that is zero, not whole microseconds or beyond the time range is Invalid (F423) [SD]. An invocation queued again (redelivery, reselection) keeps the preference of the call's last dispatch, its wait counted from that queueing, and a dispatch without one clears it [SD] (F417 to F420, F422, F423, F427, F428)
        // `avoid_session`: a claim by that Session skips the invocation while it is younger than 1 s of Backend time
        // enqueues invocation(s), Queue expiry entries; removes Dispatch/Wait/RetryDue
        // entries; notifies queue channels
        // `Target::Unassigned` queues the invocation in the op's unassigned queue, which a registration of any group
        // serving the op (or of `allowed_groups` only, when given) claims from; the attempt runs in the claimer's group
        // `queue_expires_at` beyond MAX_BACKEND_TIME_MICROS (2^53 µs) → Invalid, nothing written (as a deadline and a wait's end)
        // Transition::Applied(Moved) | Stale — a dispatch sent again finds the call queued already: Stale
    async fn dispatch_and_claim(&self, call: &CallId, d: DispatchSpec, claim: LocalClaim) -> Result<DispatchedClaim>;  // `dispatch` of a unicast call to the group of the registration `claim` names and the claim of that one invocation for the registration, in one atomic step: the attempt, its lease and timers, the credit used and `group_max_in_flight` are what a `dispatch` and a `claim_invocations` leave, and no queue notification is published. It claims only while the call is `ADMITTED`, the registration is live for the Session named, it has a free credit, its group has room, the call's queue expiry has not come, the invocation is not one it is kept from (its Session avoided, instance labels it lacks) and no older invocation the registration may claim, of any op it serves, waits in the group's queue or the unassigned queue; otherwise it applies a plain `dispatch` and says why (`NotClaimed`). Idempotent by `claim.claim_id`, a repeat answering the claim as found made, without the call's outcome; a claim id reused for another claim, or one `claim_invocations` used, is a `Conflict`; a target that is not a unicast call's own group, another group or an op than the registration's (whenever the Backend still holds the registration, whatever the call is in), a queue expiry or lease the Backend cannot represent is `Invalid` and writes nothing, also as a repeat
    async fn claim_invocations(&self, c: ClaimRequest) -> Result<Claimed>;
        // ClaimRequest{claim_id, reg_id, session_id, node_id, max: u32, lease_ttl, continuation: Option<ClaimContinuation>}; the attempts the claim
        // starts take the span ids their invocations were dispatched with. Claimed{invocations, continuation, passed_over}: a claim passes over
        // (skips, or deletes as stale) at most CLAIM_PASS_BOUND = 256 [SD] entries of each queue it reads, an entry it takes is
        // never counted, and it says when it stopped at the bound, with a continuation, so that more may be claimable [SD]. One
        // script is bounded by the queues of the registration times 256 entries passed over [SD]. The Backend keeps no position
        // of a claim [SD]: a claim reads each queue from its head, or from where the continuation of its request left it, and a
        // continuation is the opaque text of the adapter naming the registration and the position of each queue read (an entry
        // that left the queue still places it, by its order) [SD]. The node keeps where the last answered claim of a registration
        // stopped and passes that continuation in the registration's next claim, in the same turn or the next, so a wake or a poll does
        // not restart at the head while a chain is unfinished; a claim made with none starts at the head [SD]. A chain ends when a
        // claim answers no continuation or fills the credits; a claim that fails drops the continuation, and a claim whose answer is
        // unknown is repeated with its own continuation and goes on from the one it then answers; the node goes on from the
        // continuation with the registration's next claim. Within one chain no entry is read twice. The continuation is part of the request's identity: a replay returns the same answer, continuation included, and
        // the same claim_id with another continuation, or none, is a conflict of the claim id; `passed_over` says whether the claim passed over a queued invocation, not yet past its queue expiry, that only the claim's Session is kept from (`avoid_session`, for a second), which another registration of the group may take, and is false for an empty queue, an expired entry, an entry only another group may claim and an entry a group limit holds back; a replay answers it as the first send did [SD]; a continuation that is garbled, was
        // handed out for another registration, or names a queue the registration does not serve (an op it does not serve, or
        // the queue of another group), is Invalid and nothing is written [SD].
        // pops eligible queued invocations of the registration's (op, group) queues and the ops' unassigned
        // queues (respecting an invocation's allowed_groups). An invocation is claimable only if its
        // call/branch is non-terminal, not cancelled, its attempt == the branch's current_attempt, and its
        // queue expiry has not passed; stale invocations are deleted. Honours group_max_in_flight using the
        // limit for the claimer's group read from the candidate call's `group_limits` field (written at
        // admission from the PolicySnapshot), and avoid_session. → RUNNING; creates attempt assignment, adds the
        // attempt to the group in-flight set, AttemptLease (+ AttemptTimeout, Progress) expiry entries.
        // The group in-flight set counts attempts that are live (stopping ones too) and whose lease has not passed;
        // an invocation taken from the unassigned queue counts against the claimer's group; the check and the entry
        // are one step, so parallel claimers take exactly the limit.
        // The set is counted only where the claimed call names a limit for the claimer's group; a call without one is
        // claimed without reading the set's members.
        // Idempotent by claim_id (replay returns the same invocations).
    async fn complete(&self, a: &AttemptRef, r: AttemptResult, next: Next) -> Result<Completion>;
        // responder-produced result; rules of §13.5 (first-wins, attempt currency, stopping).
        // `next` = core-computed continuation if this result is a non-final current-attempt outcome:
        // Next::Final | RetryAt(Ts) | Redeliver{queue_expires_at, span_id}; Stop and StopAndRetryAt keep the attempt live and
        // are Invalid. A winning result is final whatever `next` is; a non-current attempt's result ends only that
        // attempt. Completion::Accepted{is_final: bool, moved: Moved} | AlreadyCompleted | Gone
        // an exact replay returns the original completion with moved.made = Replay
        // Every attempt-ending effect removes the attempt from the group in-flight set and its expiry entries.
    async fn resolve(&self, r: Resolve) -> Result<Transition>;
        // node/reaper-produced outcomes, each with core-computed Next:
        // Resolve::{AttemptLost, AttemptTimedOut, ProgressMissed, QueueExpired{outcome}, QueueReselected{group, queue_expires_at}, WaitExpired, Deadline,
        //           StopGraceExpired, CollectSatisfied, StreamInterrupted{detail_code}, StreamIdle, StreamViolated{outcome}, Fail{outcome}}
        //   Fail of an attempt no responder has claimed targets the call and the attempt number the failing party read
        //   (ResolveTarget::Unclaimed): applied only to the current attempt of an ADMITTED, WAITING or BACKOFF call while
        //   Backend time is before its deadline, and for a WAITING call once Backend time has reached its `wait_until`,
        //   otherwise Stale (ADR 0116). The same Fail of an attempt no responder has claimed, of a branch of a Broadcast
        //   (ResolveTarget::Branch), names the branch and the attempt it backs off for and applies under the same
        //   conditions, to a branch in BACKOFF only [SD]
        //   WaitExpired targets a call and takes Next::Final: once Backend time has reached its `wait_until` and is
        //   before its deadline, a WAITING call completes NO_RESPONDERS, executed NO; otherwise Stale
        //   QueueExpired carries the core's OVERLOADED or NO_RESPONDERS (§11.5 step 4), so `next` can depend on it
        //   QueueReselected [SD] targets the attempt of a unicast call whose invocation waits in a group queue and takes Next::Final: once
        //   Backend time has reached its queue expiry and is before the deadline it moves the invocation to the queue of `group`, as one step,
        //   adds the group it leaves to the branch's `passed_over`, keeps the attempt, its span, its retries and the deadline, and sets its
        //   `Queue` entry to `queue_expires_at`; otherwise Stale. A Broadcast branch, the unassigned queue and the group it already waits in are Invalid (ADR 0219)
        //   + target (attempt ref or call/branch)
        //   + Next::{Final, RetryAt, Redeliver{queue_expires_at}, Stop{pending_outcome}, StopAndRetryAt}; which a reason
        //   takes is ADR 0104's table (AttemptLost/Fail of an attempt: Final, RetryAt, Redeliver; QueueExpired,
        //   WaitExpired, Fail of a call: Final, RetryAt for a call that has claimed no attempt; AttemptTimedOut,
        //   ProgressMissed: Stop, StopAndRetryAt; QueueReselected: Final; StopGraceExpired, Deadline: Final); any other pair is Invalid
        // Next::Stop / StopAndRetryAt put a running attempt into stopping (§11.10); a StopGrace entry is added
        // if the call's stored stop_grace is set. Ends of non-current attempts never trigger a retry decision or
        // redelivery; after ANY attempt end, if the branch has a pending outcome and no live attempt remains,
        // the pending outcome becomes final (§11.10 step 5).
        // A pending outcome a timer set, or the end of another attempt that is no declared error, becomes
        // DEADLINE_EXCEEDED at the call deadline instant, whichever of the deadline, the end of the stopping attempt
        // and a cancel reaches it first (§11.10 step 4b) [SD].
        // preconditions checked against the attempt/branch identity; stale → Transition::Stale; applied →
        // Transition::Applied(Moved)
    async fn progress(&self, p: &[AttemptProgress]) -> Result<Vec<AttemptState>>;
        // renews attempt leases, records progress, re-homes session/node; returns RUNNING|CANCEL_REQUESTED{reason}|GONE
        // the backend records a report with its own time in `at`, whatever time the entry carries [SD]
        // an entry that carries a report carries its id, drawn once by the node when it received the report from the responder and the same for every send of it; an entry whose id and attempt are those recorded last for its branch is that report sent again: it keeps the first stamp, announces nothing and re-arms nothing, and renews the lease as any heartbeat does. Any other entry with a report is a new report, also one of equal content with another id, one with the same id on the next attempt of the branch and one with the same id on another branch of a Broadcast. Only the last id of a branch is remembered, so a report A, then B, then A again records A anew; no node sends A after B, because a Session keeps a report whose `progress` call may have been applied or was not executed only until its next heartbeat pass is answered, a newer report of the attempt replaces it, or the attempt or the Session ends [SD]
        // a Session renews or re-homes only an attempt it holds: its own, or one claimed through a live registration it holds that belongs to the client the attempt was claimed for; to any other Session the attempt is GONE and nothing changes [SD]
    async fn cancel(&self, s: CallSelector, c: CancelRequest) -> Result<CancelResult>;
        // CancelRequest{reason, by}. No live attempt → queued invocations deleted, COMPLETED(CANCELLED,
        // executed per §12.5); live attempts → cancel flag, every running attempt marked stopping with
        // pending outcome CANCELLED (+StopGrace if the call's stop_grace is set), queued invocations deleted,
        // CancelAttempt notifications; terminal or decided (broadcast) → no-op returning the outcome
        // CancelResult::Stopping{call_id, moved} | Finished{call_id, outcome, moved} | NotFound; a cancel that finds
        // the call finished, or its attempts stopping already, reports moved.made = Replay
        // CallSelector::IdempotencyKey{op, scope, key} cancels the call the live Dedup Record of (op, scope, key) names, in
        // the same atomic step as a cancel by CallId; no live record (another scope or op, unknown, expired, a lost call)
        // → NotFound and nothing changes; a COMPLETED record → Finished with the call's outcome, made = Replay. A reason
        // over 256 characters is Invalid whatever the selector (ADR 0109)
    async fn call(&self, id: &CallId) -> Result<Option<CallRecord>>;
        // [SD] What a party waiting on a call reads of it (ADR 0710): the projection of `call` onto the facts a wait needs (op, tenant,
        // the policy's dispatch, timeout and payload encryption, state, deadline, cancel mark, progress, outcome, the unicast branch's
        // pending outcome, the decided outcome with its branches, the attempts made), so an adapter reads and sends little. None for
        // an unknown or expired call, as `call` answers.
    async fn call_status(&self, id: &CallId) -> Result<Option<CallStatus>>;
    async fn calls(&self, f: CallFilter, page: Page) -> Result<Paged<CallSummary>>;
    async fn result(&self, id: &CallId) -> Result<Option<StoredResult>>;
        // Broadcast: the results of the branches as they stand (ADR 0143): before the decision the terminal branches in the
        // order of the dispatch, each with its outcome and the response of a winning OK; from the decision on the decided
        // snapshot. Empty for a call that is not a dispatched Broadcast; None for an unknown or expired call. [SD] The groups in
        // `excluded` (the ones the reader already has) are left out; an unknown group is ignored, the rest keep their order
    async fn branch_results(&self, id: &CallId, excluded: &BTreeSet<String>) -> Result<Option<Vec<BranchResult>>>;
    async fn dedup_record(&self, op: &OpId, scope: &str, key: &str) -> Result<Option<DedupRecord>>;

    // ── streams (§16) ─────────────────────────────────────────────────────
    async fn grant(&self, s: &StreamRef, granted_seq: u64, granted_bytes: u64) -> Result<()>;
        // monotonic max; publishes StreamActivity on Call(call_id)
    async fn stream_state(&self, s: &StreamRef) -> Result<StreamState>;
        // {granted_seq, granted_bytes, last_seq, cum_bytes, closed: bool, call_terminal: bool}
    async fn append(&self, s: &StreamRef, item: StreamItem) -> Result<AppendResult>;
        // AppendResult::Ok | Duplicate | NoCredit | SeqConflict | Closed ; refreshes STREAM_IDLE expiry once the call has been claimed (an item taken before the claim arms no entry, F345); an item is charged the bytes it carries, the plaintext size, and never the length of its sealed payload (F407) [SD]
    async fn read(&self, s: &StreamRef, from_seq: u64, max: u32) -> Result<Vec<StreamItem>>;  // MAY trim < from_seq
    async fn streaming_calls_of(&self, node_id: &NodeId) -> Result<Vec<CallId>>;
        // the streaming calls not terminal with a party on the node (caller's node or a live attempt's), by call id; ADR 0241

    // ── expiry (§22) ──────────────────────────────────────────────────────
    async fn claim_expired(&self, claim_id: ClaimId, kind: ExpiryKind, batch: u32, claim_ttl: Duration) -> Result<Vec<Expired>>;
        // returns entries with expires_at ≤ now, hiding them for claim_ttl (visibility timeout); idempotent by claim_id within kind, so a reaper can repeat it after a lost answer
    async fn release_expired(&self, kind: ExpiryKind, claim_id: &ClaimId) -> Result<()>;
        // gives up a live claim: the entries it still holds are due at once
    async fn ack_expired(&self, kind: ExpiryKind, claim_id: &ClaimId, ids: &[ExpiryId]) -> Result<()>;   // remove without action, for the claim that holds the entries
    async fn sweep(&self, kind: SweepKind, batch: u32) -> Result<u64>;
        // deletes no more than `batch` records of the kind and returns how many. For `Dedup` that includes an `IN_FLIGHT` record whose call record is gone (a failover lost it); the expired records count first and the sweep looks at no more `IN_FLIGHT` records than the batch they left, deleting those whose call is gone and keeping the rest [SD] (F408 to F410, F424, F426)

    // ── notifications (§22.4) ─────────────────────────────────────────────
    async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream>;
    async fn unsubscribe(&self, channels: &[Channel]) -> Result<()>;
    async fn notify(&self, channel: Channel, event: Event) -> Result<()>;

    // ── crypto & audit (§27, §28.4) ───────────────────────────────────────
    async fn put_dek(&self, dek: WrappedDek) -> Result<()>;                  // idempotent by dek_id
    async fn dek(&self, id: &DekId) -> Result<Option<WrappedDek>>;
    async fn append_audit(&self, e: AuditEvent) -> Result<()>;
    async fn audit(&self, f: AuditFilter, page: Page) -> Result<Paged<AuditEvent>>;
}
```

`append_audit` keeps events in the order they are appended and `audit` lists the events matching `AuditFilter` newest appended first, hiding any whose time plus `audit.retention` has passed, and pages by a position cursor [SD] ([ADR 0355](../adr/0355-an-audit-listing-is-newest-appended-first-and-pages-by-a-position-cursor.md)). An append refuses an event without an id or an action, dated before the Unix epoch or dated beyond a bound past the Backend's time, and deletes the events whose retention ended [SD] ([ADR 0372](../adr/0372-an-audit-event-dated-beyond-a-bound-past-the-backend-s-time-is-invalid.md)); it is not idempotent by id [SD] ([ADR 0370](../adr/0370-the-redis-audit-stream-is-one-stream-appended-with-xadd-and-trimmed-minid-and-an-append-is-not-idempotent-by-id.md)). A listing examines a bounded number of entries per call and may return a short page, even an empty one, with a cursor to go on from [SD] ([ADR 0371](../adr/0371-an-audit-listing-examines-a-bounded-number-of-entries-and-may-return-a-short-page-with-a-cursor.md)). An adapter is given `audit.retention` and `registry.retained_revisions` when the node builds it, since `sweep` takes neither ([ADR 0356](../adr/0356-the-adapters-are-given-the-retention-at-construction-and-their-trims-agree-by-reads-that-hide-what-trims-leave.md)); `sweep(Audit, batch)` deletes up to `batch` expired events, and `sweep(Revisions, batch)` deletes revisions as set out next.

`sweep(Revisions)` deletes, per contract, the revisions beyond the latest `registry.retained_revisions` once the one summed bound of [§9.3](09-registry.md) has passed since the revision that replaced each was pushed, oldest first up to `batch`, and never the latest; the adapter is given the count and the bound at construction and computes nothing from config, and a sweep does not advance the contracts sequence [SD] ([ADR 0408](../adr/0408-a-revision-stopped-being-the-latest-when-the-next-was-pushed-and-is-swept-from-the-instant-its-bound-has-passed.md), [ADR 0409](../adr/0409-the-adapters-are-given-the-retained-count-and-the-one-summed-age-at-construction.md), [ADR 0410](../adr/0410-a-revision-sweep-deletes-the-oldest-revisions-of-a-contract-first-up-to-its-batch-and-two-nodes-delete-each-once.md), [ADR 0411](../adr/0411-a-revision-sweep-never-deletes-the-latest-revision-and-does-not-move-the-contracts-sequence.md)).

`acquire_sampler(node, ttl)` and `release_sampler(node)` hold one lease for the whole Backend that makes one node at a time the sampler of the cluster-wide gauges: granted when free or when its end has been reached by Backend time, renewed by its holder, never taken from a holder whose lease is live (answered `HeldBy` with the holder), and given up at once by a release of its holder, which changes nothing for another node [SD] ([ADR 0491](../adr/0491-the-sampler-lease-is-one-key-the-backend-grants-to-one-node-at-a-time.md)). `cluster_counts()` reads, in one step and without a walk of every call that exists, the calls in flight by op (admitted and not terminal; a Broadcast is one call), the invocations each queue holds by op and queue (the unassigned queue apart), and by op and group the live registrations and the sum of the credits they last advertised; a key is present only for something that exists [SD] ([ADR 0493](../adr/0493-the-cluster-counts-are-four-definitions-read-in-one-step.md), [ADR 0494](../adr/0494-the-memory-adapter-counts-by-a-walk-and-redis-by-a-counter-and-two-indexes-never-a-scan-of-every-call.md)).

Relative to the method set sketched during design (capabilities, now, put_revision, contracts, node_heartbeat, register, renew, deregister, members, admit, dispatch, claim_invocations, complete, progress, cancel, call, append/read, claim_expired, sweep, subscribe/notify), this spec adds methods needed to make every transition semantic and atomic: `wait`, `resolve` (node/reaper outcomes), `grant` and `stream_state` (stream credits), `ack_expired`, read-only listing methods for the control plane, contract deletion/history, DEK and audit storage, layout/migrate. All follow [§19.1](19-backend-abstraction.md).

Key types (abbreviated; full definitions in `ostrel-backend/src/types/`):

```rust
pub struct NewCall {
    pub call_id: CallId, pub op: OpId, pub record: CallRecordInit,   // everything in §11.7 known at admission
    pub forwarded_token: Option<ForwardedToken>,                     // the raw user token of an op with forward_token, never empty
    pub timeout: Duration, pub dispatch_grace: Duration,             // deadline = admitted_at + timeout, stamped by the Backend; Dispatch watchdog at admitted_at + dispatch_grace
    pub dedup: Option<DedupSpec>, pub quotas: Vec<QuotaCheck>,
    pub span_id: SpanId,                                             // the call's span, drawn by the node; stored, never derived
}
// ForwardedToken: the token's bytes, whose Debug output is redacted. The Backend keeps it in a field of the call record
// of its own, beside `record` and never inside it, returns it as `Invocation.forwarded_token` of every claim and as
// `CallRecord.forwarded_token`, and deletes it in the step that makes the call terminal (a unicast call's completion, a
// Broadcast's completion, and so every `complete`, `cancel` and `resolve` that ends a call, F347–F354) [SD]; once the call is
// terminal no operation of the port returns it, a claim sent again included, F355–F356 [SD]; a claim sent again for a Broadcast branch that has ended is handed none even while another branch runs, F358 [SD]. An empty token is
// `Invalid`. It is no part of what makes two sends of `admit` the same: a send of a call that ended does not bring it back.
// SpanId: 8 bytes, never all zero (W3C trace context). CallRecord.span_id, AttemptRecord.span_id and
// Invocation.attempt_span_id are SpanId: every call has the id its admission carried and every attempt the id of its dispatch.
// An admission that replays a call, or joins one (a dedup attach or conflict), leaves the id stored first [SD].
pub struct DedupSpec { pub scope_hash: [u8;32], pub key_hash: [u8;32], pub request_hash: [u8;32] }
pub enum QuotaCheck {
    Rate { name: String, key_hash: [u8;32], rate_per_second: f64, burst: u32 },
    Concurrency { name: String, key_hash: [u8;32], max_in_flight: u32 },   // slot held until call terminal, never released by time
}
pub struct AttemptRef { pub call_id: CallId, pub branch: Branch /* "" = unicast, else group name */, pub attempt: AttemptNumber /* ≥ 1 */ }
pub enum AttemptResult {
    Ok { result: Bytes }, AppError { err: AppErrorBlob, retryable: bool },
        // AppErrorBlob: an encoded AppError whose payload alone is enveloped (§27); its type, retryable and message
        // stay readable, and the backend returns it as stored in Outcome.app_error of the attempt and the call.
        // A blob that does not decode, names no type or contradicts `retryable` → Invalid; nothing changes.
    Failed { detail: String, detail_code: String }, Cancelled,
}
pub enum Next {
    Final,                                   // final for the branch — unless another attempt is still live, in
                                             // which case it becomes the pending outcome (§11.10 step 4a)
    RetryAt(Ts),                             // attempt ended; current_attempt += 1; retries += 1; BACKOFF; RetryDue
    Redeliver { queue_expires_at: Ts, span_id: SpanId }, // attempt ended (lease lost); current_attempt += 1 and enqueued now,
                                             // same group; redeliveries += 1 (retries unchanged)
    Stop { pending_outcome: Outcome },       // attempt stays live but stopping; branch gets pending outcome
    StopAndRetryAt(Ts),                      // attempt stays live but stopping (non-current); current_attempt += 1;
                                             // retries += 1; BACKOFF; RetryDue at ts (attempt/progress timeout)
}
pub enum CollectRule { All, FirstOk, Quorum(NonZeroU32) }   // stored on the call; applied as counting
pub struct Invocation {
    pub attempt_ref: AttemptRef, pub op: OpId, pub revision: RevisionNumber, pub exchange_pattern: ExchangePattern,
    pub deadline: Ts, pub idempotency_key: Option<String>, pub payload: Bytes /* maybe encrypted */,
    pub metadata: Bytes /* encoded CallMetadata, maybe encrypted */, pub forward: Bytes /* encoded ForwardBlob, maybe encrypted */,
    pub forwarded_token: Option<ForwardedToken> /* while the call has not ended */,
    pub trace: TraceContext,
    pub lease_expires_at: Ts,
    pub tenant: String, pub declared_errors: Vec<String>,
    pub progress_interval: Option<Duration>, pub attempt_deadline: Option<Ts> /* its own claim + attempt_timeout */,
    pub attempt_span_id: SpanId /* the attempt's span, the id its dispatch carried */,
}
pub enum ExpiryKind {
    NodeLease, Dispatch, AttemptLease, AttemptTimeout, Progress, StopGrace,
    Queue, Wait, RetryDue, CallDeadline, StreamIdle,
}
pub enum SweepKind { Calls, Results, Dedup, Streams, Registrations, Nodes, Revisions, Deks, Audit, Quotas }
pub enum QueueGroup { Group(GroupName), Unassigned /* text "*" */ }
pub enum Channel { Contracts, Membership, Queue{op: OpId, group: QueueGroup}, Call(CallId), Node(NodeId) }
    // names: contracts, membership, queue:{op}:{group}, call:{call_id}, node:{node_id}
pub enum Event {
    ContractsChanged{seq: Seq}, MembershipChanged{op: OpId},
    Enqueued{op: OpId, group: QueueGroup},
    CallChanged{call_id: CallId, state: CallState},          // terminal, progress, branch result, stream activity, cancel
    CancelAttempt{attempt: AttemptRef, reason: String},      // to the node holding the attempt's session
    StreamActivity{stream: StreamRef},
}
```

### What a transition made

The answer of `admit`, `dispatch`, `complete`, `resolve` and `cancel` says what the transition made, in the same atomic step, so an observer counts outcomes without reading the call back:

```rust
pub enum Made { New, Replay }
pub struct Moved { pub made: Made, pub call: CallMove, pub attempts: Vec<AttemptMove> }
pub struct CallMove { pub op: OpId, pub exchange_pattern: ExchangePattern, pub admitted_at: Ts, pub left: CallState, pub entered: CallState, pub outcome: Option<Outcome>, pub led_to: LedTo }
pub enum LedTo { Nothing, Retry { outcome: Outcome }, Redelivery { group: GroupName } }
pub struct AttemptMove { pub attempt: AttemptRef, pub op: OpId, pub group: GroupName, pub left: AttemptPhase, pub entered: AttemptPhase, pub outcome: Option<Outcome> }
pub enum AttemptPhase { Running, Stopping, Ended }
```

- `Made::New`: this request made the change. `CallMove` names the state the call left and the state it entered (equal while a running call has an attempt start stopping), with the call's final `outcome` once it is `COMPLETED`; an `AttemptMove` is listed for each attempt that ended or began stopping, with its own `outcome` once it ended. An attempt that was queued and never claimed moves no attempt.
- Every move names whose call it was, so that an observer labels and times what it counts from the answer alone: the call's `op`, its `exchange_pattern` and the Backend time it was `admitted_at`, and for each attempt the `op` of its call and the `group` it was claimed in. A replay names the same as the first answer; a Backend returns what the record already holds and decides nothing [SD] ([ADR 0172](../adr/0172-a-move-names-whose-call-it-was-so-that-metrics-are-counted-from-the-answer-of-a-transition.md)).
- A move names what the end of an attempt led to, at most one per transition, in `led_to`, which no call state shows for a Broadcast branch or an attempt stopped for a retry: `Retry{outcome}` when the branch backs off for another attempt, with the outcome of the attempt retried (its own outcome when it ended, the outcome a failing party decided when no responder claimed it, the outcome of its timer when it was stopped for the retry), `Redelivery{group}` when the invocation was queued again in the group the attempt was claimed in, `Nothing` otherwise. The answer to a `complete` sent again names what the first answer named (a result accepted before this field existed names nothing) [SD] ([ADR 0174](../adr/0174-a-move-names-what-the-end-of-an-attempt-led-to-so-that-retries-and-redeliveries-are-counted-from-the-answer-of-a-transition.md)).
- `Made::Replay`: an earlier send of the same request had made the change, so nothing moved now: every state a replay names is the state the call and its attempts are in, and the attempts it lists are the ones the request concerned (an exact `complete` replay lists its attempt, a repeated `cancel` of a running call lists the stopping attempts, a repeated `cancel` of a finished call lists none). A replay is what a transition whose answer was lost reports when it is sent again.
- Only the identity of a request that the Backend can recognise is a replay: an `admit` by `call_id` and a `complete` by attempt and result, a `cancel` that finds its flag set or its call finished. A `dispatch` or `resolve` sent again finds its precondition gone and is `Stale`, as before; only the answer to its first send says what it made.
- A node counts each call and attempt outcome once, when it reads `Made::New` with an `outcome`. `claim_invocations`, `progress` and `register` report no move, and `wait` reports the call entering or staying in `WAITING` with no outcome and no attempt: none of them ends an attempt or a call.
- [SD] What the Backend keeps and answers for the node's spans (§28.1), each field stored as sent or as the transition made it, none decided by the Backend: `CallMove.sampled`, whether the sampled bit of the trace flags the call was admitted with is set, on every move of the call, a replay too ([ADR 0467](../adr/0467-a-move-says-whether-the-trace-of-its-call-is-sampled.md)); `AttemptRecord.redelivered`, whether the end of the attempt led to the redelivery of its invocation, set by the transition that redelivered and dated by the attempt's `ended_at` ([ADR 0468](../adr/0468-the-record-says-whether-the-end-of-an-attempt-led-to-a-redelivery.md)). `BranchRecord.scheduled_retries`, each retry the branch scheduled in the order they were scheduled, as the attempt it will make, the Backend time of the transition that scheduled it and its due time, so that the node's call span dates a `retry_scheduled` event and its delay ([ADR 0469](../adr/0469-the-record-dates-each-retry-a-branch-scheduled-and-when-it-is-due.md)). `DispatchedAttempt.queued_at` and `DispatchedAttempt.unclaimed_end`, the Backend time of the dispatch or redelivery that queued an attempt's invocation and, for an attempt that left the queue with nobody having claimed it, the time and outcome of its end and the group of the queue it left (none for the unassigned queue), written by the transition that took the invocation off the queue so that the call span's attempts that no Responder claimed are dated ([ADR 0471](../adr/0471-the-record-dates-the-queueing-of-an-attempt-and-the-end-of-one-nobody-claimed.md)). `CallRecordInit.trace_user_attributes`, the attributes of the user that the node lists, already cut, kept with the call as admitted and returned whole with its `init`, which is user data at rest ([ADR 0473](../adr/0473-the-attributes-of-a-calls-user-that-the-spans-show-are-stored-on-the-call-at-admission-and-payload-encryption-must-cover-them.md)).

Transitions that change call state, a transition that ends a branch of a Broadcast without changing it, and the transition that decides a Broadcast's outcome whether or not a branch ended in it (a deadline or a cancel that stops every running branch), publish `CallChanged` on `Call(call_id)`, once for one transition; a `progress` call that records a report publishes it once for each call it recorded a report for, not once for each entry that did [SD]; dispatch publishes `Enqueued` on `Queue{op, group}`; register/deregister/expiry publish `MembershipChanged`; every transition that stops a running attempt (a cancel, the call deadline, an attempt or progress timeout, a failure the core decides, a winning result that supersedes it, a Collect Policy that is satisfied) publishes `CancelAttempt{attempt, reason}` on `Node(node_id)` of the node the attempt is leased to now, in the order of the transitions, and a re-homed attempt's next one goes to its new node. Notifications are hints: a subscriber that connects late or loses its connection or notifications misses events, an adapter whose delivery can lapse tells each subscription it lapsed for with a `Delivery` notice that no channel carries (`Interrupted` when it stops, `Resumed` when it is back or when the subscription's inbox dropped events), which makes the call watch of a party read the call again [SD] ([ADR 1221](../adr/1221-the-poll-of-a-party-whose-call-notifications-are-delivered-doubles-up-to-thirty-seconds.md)), and the `progress` answer `CANCEL_REQUESTED{reason}` is the guarantee ([ADR 0109](../adr/0109-a-cancel-by-key-is-the-cancel-of-the-call-a-record-names-and-the-event-stream-of-a-node-is-the-one-the-port-has.md)). Publishing happens inside the atomic transition where the backend supports it, otherwise immediately after. [SD] Per channel and per subscription, events are delivered in the order of the calls that published them returned, so a `notify` made after a transition returned is delivered after every event that transition published; the memory adapter holds it with one queue per subscription, the Redis adapter by publishing inside the script and reading each subscription from one connection, over which Redis delivers a channel's messages in publish order, and the Postgres adapter by calling `pg_notify` inside the function, whose notice Postgres delivers at commit in commit order, with each Ostrel channel carried by one Postgres channel of one listen connection ([§21a.4](21a-backend-postgres.md)) (conformance F244).

## 19.4 Expiry claiming

- `claim_expired(claim_id, kind, batch, claim_ttl)` atomically selects up to `batch` entries with `expires_at ≤ now` and re-schedules each to `now + claim_ttl` (hidden while being processed). It returns `Expired{id, kind, subject}`. The kind fixes what the subject is: a node (`NodeLease`), a call (`Dispatch`, `Wait`, `CallDeadline`, `StreamIdle`), a call/branch (`RetryDue`) or an attempt (`AttemptLease`, `AttemptTimeout`, `Progress`, `StopGrace`, and `Queue`, whose invocation is identified by its attempt).
- `claim_expired(claim_id, kind, batch, claim_ttl)` is the one claim of due entries, and a reaper may repeat and give it up. It is idempotent by `claim_id` within `kind`: while the claim's hold lasts a replay returns the entries the claim still holds (not those acknowledged, removed by their transition, moved, or claimed by another claim since) and changes nothing, so the hold stays where the first claim put it; a claim whose hold has lapsed is no claim and the id claims afresh; a replay with another `batch` or `claim_ttl` is `Invalid` and writes nothing. `release_expired(kind, claim_id)` makes the entries the live claim still holds due at once and forgets the claim; an unknown, lapsed or released claim changes nothing (ADR 0197) [SD].
- The reaper then performs the corresponding transition (`resolve`, `dispatch`, …), which **removes** the entry atomically as part of the state change; or calls `ack_expired` if the subject no longer needs action (state moved on). `ack_expired(kind, claim_id, ids)` removes an entry only while that claim is the entry's holder, the claim that hid it: an entry a transition moved or created again since the claim (a progress report, the next backoff, a reselection) has no holder and is left where that put it, because its subject still needs it, and so is an entry another claim took after the hold lapsed; an acknowledgement by a claim that is not the holder is `Ok` and changes nothing, as does that of an unknown id or of an entry nobody claimed (ADR 0123, ADR 0197) [SD].
- A reaper pass starts handling an entry only within half of `claim_ttl` after the claim was first sent, by the node's monotonic clock (a repeat counts from the first send); the entries it has no time left for come due again after the hold, for any node's next pass, neither acknowledged nor lost (ADR 0123) [SD].
- If a node dies mid-processing, the entry reappears after `claim_ttl` [SD: 30 s] and another node handles it. Transitions are idempotent/stale-checked, so double handling is harmless.

## 19.5 Errors

`BackendError::{NotExecuted, Ambiguous, Conflict, Invalid, Internal}`:
- `NotExecuted`: the adapter can prove the operation had no effect (e.g. no connection, command never written to the socket).
- `Ambiguous`: timeout or connection loss after sending; the operation may or may not have executed.

A node whose last three admission attempts ended `Ambiguous` or `Internal` (and none was answered in between) refuses the admissions that arrive next before any Backend command, probing the Backend once a second ([§11.1](11-call-lifecycle.md), [ADR 1222](../adr/1222-a-node-whose-backend-stopped-confirming-admissions-refuses-them-ahead-of-it-and-probes-once-an-interval.md)); an attempt the caller's deadline ended counts for neither.

Since every mutating method is idempotent ([§19.1](19-backend-abstraction.md) rule 3), nodes retry both kinds with jittered backoff (max 3 tries, a try the Backend never answers costing once `backend.redis.command_timeout` — up to twice when the connection must be re-established first — or, on Postgres, twice `backend.postgres.command_timeout` before the client drops its connection — for a try that carries reads coalesced into one transaction, a command timeout for each read and one more, up to 33 at the batch's cap of 32, a bound every read of the batch shares — and only the call deadline capping the tries [SD], [ADR 0070](../adr/0070-core-admission-and-its-local-backend-fake.md), [ADR 1308](../adr/1308-the-postgres-backend-pools-its-connections-with-deadpool-postgres.md)) using the **same** identifiers (`call_id`, `claim_id`, attempt refs); a call whose policy lists `UNAVAILABLE` keeps retrying its `admit` for as long as its retry rule allows (its `max_attempts`, its backoff and the headroom before its deadline) ([§13.3](13-retries-redelivery.md), [ADR 0114](../adr/0114-the-node-retries-an-admission-as-the-calls-retry-rule-says-where-the-policy-retries-throttled-or-unavailable.md)). If retries are exhausted: for `admit`, see [§11.1](11-call-lifecycle.md) (`UNAVAILABLE` only if the last error is `NotExecuted`, else `INTERNAL/BACKEND_AMBIGUOUS` with the call_id); for `dispatch`, the `Dispatch` watchdog finishes the job; for `claim_invocations`, any invocations claimed but never delivered simply hit their attempt lease (`RESPONDER_LOST`/redelivery) — acceptable because they never reached a handler, and for AT_MOST_ONCE the attempt's `executed` is recorded as `UNKNOWN` conservatively.

**A call held across a Backend crash.** A call a node holds open (its caller attached, its attempt delivered) when its Backend crashes (the Postgres or Redis process behind it) may end `INTERNAL` with `executed` `UNKNOWN` and no detail code, though the Backend recovers with its data and the node's commands answered `NotExecuted` during the recovery. This is accepted for now: `UNKNOWN` is the conservative answer, so no guarantee of [§12](12-outcomes.md) weakens, and a recovered Backend serves new calls. Whether such a call survives the crash, or ends with a detail code that names it, is a requirement of the native Backend's plan ([M15](31-milestones.md#m15--the-native-backend)) [SD].

## 19.6 Conformance suite

- Lives in `ostrel-backend` as a public test harness (module `conformance`, cargo feature `conformance`): `run_conformance!(factory)` with a `BackendFactory` expands to one test per catalogue entry, each on a fresh Backend. Each adapter crate runs it in CI (`memory` always; `redis` against a Redis/Valkey container via testcontainers; `postgres` in six variants against Postgres containers via testcontainers: PostgreSQL 15 plain, the newest stable major plain, the newest over TLS, the newest as a least-privilege role, the newest through PgBouncer in transaction mode with notifications off, and the newest through PgBouncer with a direct listen URL, [§21a](21a-backend-postgres.md)).
- Uses a controllable clock: the memory backend accepts an injected `Clock`; for Redis, tests advance time by adjusting the `now` offset used by the adapter's test mode (scripts receive time via an optional argument that is honoured only when compiled with `test-clock` feature); for Postgres, the adapter's test mode sets the injected clock's reading as a transaction-local setting the functions honour instead of `now()`, under the same feature ([§21a.2](21a-backend-postgres.md)) [SD].
- Fault injection: dropped notifications (subscription returns nothing), node death between claim and transition (claim then drop), duplicate method invocations, backend unavailability for N calls. Injected by `FaultyBackend`, a decorator around any adapter.
- Test catalogue: [Appendix F](f-conformance-catalogue.md). Every method has positive, negative, concurrency (parallel racing callers on multiple simulated nodes) and expiry tests.
