//! A Backend fake for the core's unit tests, by maintainer decision: the core may not depend on a Backend adapter,
//! even as a dev-dependency.
//!
//! It implements only what the core loop's use cases need, as the port documents it: `now` from its own
//! `ManualClock`, the contract reads (`contracts`, `revision`) over revisions the test stores, `admit` with the
//! replay and conflict rules of the conformance suite (F17, F72, F115), the node transitions
//! (`node_heartbeat`, `node_leave`, `nodes`), the membership a test sets or the live registrations make, the
//! registration transitions (`register`, `renew`, `deregister`), and the transitions of a unicast call without
//! retries — `dispatch`, `claim_invocations`, `complete`, `progress`, `resolve` of a pre-claim outcome, a queue
//! expiry, a deadline, a stop grace and a lost attempt lease, `cancel`, `call` and `result`.
//!
//! It keeps the claimable expiry index behind it: the `NodeLease` entry of every node that heartbeated and the
//! `Dispatch`, `CallDeadline`, `Queue`, `AttemptLease` and `StopGrace` entries of every call, each removed by
//! the transition that ends what it is about, claimed through `claim_expired` with its visibility timeout and
//! removed by `ack_expired`. `sweep` deletes the records the core loop leaves behind. Scripted replies make the
//! next calls fail the way networks do or answer `Stale`. It records every method called, in order. Every other
//! method fails loudly.
//!
//! A Broadcast is modelled as far as its branches' dispatch, queue expiry and pre-claim failures go: one branch
//! per group, each backing off, retrying and ending alone. A claimed attempt of a branch, a result, a lease, a
//! timeout and a cancel are not modelled, and nor is the collect rule: a test decides a Broadcast with
//! `decide`, after which `branch_results` answers the decided snapshot, and before it the branches that ended
//! as they stand, each in the order of the dispatch.
//!
//! It can drift from the real Backends; the conformance suite is what keeps those honest.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::{
    Admission, AppendResult, AttemptProgress, AttemptRecord, AttemptResult, AttemptState,
    AuditEvent, AuditFilter, BranchRecord, CallFilter, CallMove, CallRecord, CallSelector,
    CallState, CallStatus, CallSummary, CallsShown, CancelMark, CancelReason, CancelRequest,
    CancelResult, Capabilities, Channel, ClaimContinuation, ClaimId, ClaimRequest, Claimed,
    ClusterCounts, CollectRule, Completion, ContractChange, ContractChanges, ContractDeletion,
    Cursor, DecidedOutcome, DedupRecord, DedupRecordState, DedupTerms, Deregistration,
    DispatchSpec, DispatchedAttempt, DispatchedClaim, Event, EventStream, Expired, ExpiryId,
    ExpiryKind, ExpirySubject, GroupInfo, Invocation, LeaseState, LedTo, LocalClaim, Made, Moved,
    NewCall, Next, NodeInfo, NotClaimed, OpClosureRefusal, Page, Paged, PutRevision, RecordEffect,
    RegFilter, RegRenewal, Registration, RegistrationInfo, ReportId, Resolve, ResolveReason,
    ResolveTarget, Revision, RevisionMeta, RevisionNumber, RevisionWrite, SamplerLease, Seq,
    SessionId, SpanId, StoppingMark, StoredResult, StreamItem, StreamRef, StreamState, SweepKind,
    Target, Transition, WaitAnswer, WaitEntry, WrappedDek, dedup_hash, expires_at,
};
use ostrel_backend::{
    Backend, BackendError, CLAIM_PASS_BOUND, Clock, ManualClock, Result, ShardIndex,
};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    BranchResult, ExchangePattern, Executed, Outcome, OutcomeCode, Progress,
};
use ostrel_proto::ostrel::internal::v1::CallRecordInit;

mod streams;
#[cfg(test)]
#[path = "test_backend_test.rs"]
mod test_backend_test;
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, ContractPackage, GroupName, OpId, RegId,
};
use ostrel_values::{DekId, NodeId, Ts};

/// How long an invocation that avoids a Session is kept from it.
const AVOIDING: Duration = Duration::from_secs(1);

const CAPABILITIES: Capabilities = Capabilities {
    native_expiry: false,
    notifications: false,
    durable: false,
    multi_node: false,
    max_value_bytes: 1024 * 1024,
};

const NOTIFYING_CAPABILITIES: Capabilities = Capabilities {
    notifications: true,
    ..CAPABILITIES
};

/// A method the fake received, with the arguments the tests look at.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "the recorded calls carry what the tests look at, one variant per method"
)]
pub(crate) enum FakeCall {
    Now,
    Contracts {
        since: Seq,
    },
    Revision {
        package: ContractPackage,
        rev: RevisionNumber,
    },
    NodeHeartbeat {
        node: NodeInfo,
        ttl: Duration,
    },
    NodeLeave {
        node_id: NodeId,
    },
    Nodes,
    AcquireSampler {
        node: NodeId,
        ttl: Duration,
    },
    ReleaseSampler {
        node: NodeId,
    },
    ClusterCounts,
    Admit(NewCall),
    Members {
        op: OpId,
        asker: NodeId,
    },
    Register(Registration),
    Renew {
        session: SessionId,
        regs: Vec<RegRenewal>,
    },
    Deregister {
        reg_id: RegId,
    },
    DedupRecord {
        op: OpId,
        scope: String,
        key: String,
    },
    Calls(CallFilter),
    Wait {
        call_id: CallId,
        until: Ts,
        recheck_at: Option<Ts>,
    },
    Dispatch {
        call_id: CallId,
        spec: DispatchSpec,
    },
    DispatchAndClaim {
        call_id: CallId,
        spec: DispatchSpec,
        claim: LocalClaim,
    },
    ClaimInvocations(ClaimRequest),
    Complete {
        attempt: AttemptRef,
        result: AttemptResult,
        next: Next,
    },
    Progress(Vec<AttemptProgress>),
    Resolve(Resolve),
    Cancel {
        selector: CallSelector,
        request: CancelRequest,
    },
    Call {
        call_id: CallId,
    },
    CallStatus {
        call_id: CallId,
    },
    Result {
        call_id: CallId,
    },
    BranchResults {
        call_id: CallId,
        excluded: BTreeSet<String>,
    },
    ClaimExpired {
        /// The id of the claim, which its node may repeat or release.
        claim_id: ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    },
    ReleaseExpired {
        kind: ExpiryKind,
        claim_id: ClaimId,
    },
    AckExpired {
        kind: ExpiryKind,
        ids: Vec<ExpiryId>,
    },
    Sweep {
        kind: SweepKind,
        batch: u32,
    },
    /// A method the fake does not implement.
    Refused(&'static str),
    Grant {
        stream: StreamRef,
        granted_seq: u64,
        granted_bytes: u64,
    },
    StreamState {
        stream: StreamRef,
    },
    Append {
        stream: StreamRef,
        item: StreamItem,
    },
    Read {
        stream: StreamRef,
        from_seq: u64,
        max: u32,
    },
    StreamingCallsOf {
        node_id: NodeId,
    },
    Subscribe(Vec<Channel>),
    Unsubscribe(Vec<Channel>),
    Notify {
        channel: Channel,
        event: Event,
    },
}

/// A method a test makes fail as never sent, for the methods whose failure the node must handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FailingMethod {
    Subscribe,
    NodeHeartbeat,
    AcquireSampler,
    ReleaseSampler,
    ClusterCounts,
    Members,
    /// The combined dispatch and claim fails as never sent.
    DispatchAndClaim,
    /// The combined dispatch and claim is applied and its answer is lost: the call answers `Ambiguous`.
    DispatchAndClaimAnswerLost,
    /// The listing of the live registrations fails as never sent.
    Registrations,
    Register,
    /// The registration stays: the call fails as never sent.
    Deregister,
    Renew,
    ClaimInvocations,
    /// The claim is made and its answer is lost: the call answers `Ambiguous`.
    ClaimAnswerLost,
    /// The claim is made and the call answers `Internal`, as the Redis adapter does for a script that failed
    /// after it wrote.
    ClaimInternal,
    Progress,
    /// The progress entries are applied and the call answers `Ambiguous`.
    ProgressAnswerLost,
    Cancel,
    Call,
    /// The read of the status of a call fails as never sent; the read of its record is another method.
    CallStatus,
    /// The read of the stored result of a finished call fails as never sent.
    Result,
    Revision,
    Revisions,
    BranchResults,
    Calls,
    ClaimExpired,
    /// The claim by id is made and its answer is lost: the call answers `Ambiguous`.
    ClaimExpiredAnswerLost,
    ReleaseExpired,
    AckExpired,
    Sweep,
    Now,
    DedupRecord,
    Nodes,
    Grant,
    Append,
    StreamState,
    Read,
    StreamingCallsOf,
}

/// How the fake answers one `admit`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum AdmitReply {
    /// Fails as never sent: nothing is admitted.
    NotExecuted,
    /// Fails as the shard of the op refuses it for the deletion of its contract: nothing is admitted.
    ClosedByDeletion,
    /// Fails as the shard of the op refuses it because the contract of its op is gone: nothing is admitted.
    ContractDeleted,
    /// Fails as a lost reply; `executed` says whether the call was admitted before the reply was lost.
    Ambiguous { executed: bool },
    /// Fails as invalid, as a Backend that finds the record contradicting itself: nothing is admitted.
    Invalid { detail: String },
    /// Never answers: nothing is admitted.
    NoAnswer,
    /// Answers with this admission instead of admitting.
    Answer(Admission),
    /// Admits as it does with nothing scripted.
    Apply,
    /// Takes `delay` (on the runtime's clock) to answer as `then` says.
    After {
        delay: Duration,
        then: Box<AdmitReply>,
    },
    /// Holds the admission inside the Backend, after it was recorded, until the gate is released, then answers
    /// as `then` says.
    Held {
        gate: Arc<AdmitGate>,
        then: Box<AdmitReply>,
    },
}

/// The two ends of an admission the fake holds: the test waits until the admission is inside, and lets it go.
#[derive(Debug, Default)]
pub(crate) struct AdmitGate {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

impl AdmitGate {
    pub(crate) async fn entered(&self) {
        self.entered.notified().await;
    }

    pub(crate) fn release(&self) {
        self.release.notify_one();
    }
}

impl PartialEq for AdmitGate {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

/// How the fake answers one call of a precondition-checked transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransitionReply {
    /// The call, branch or attempt has moved on: nothing changes.
    Stale,
    /// Fails as never sent.
    NotExecuted,
}

/// How the fake answers one `complete`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum CompleteReply {
    /// Fails as never sent, which a node may repeat.
    NotExecuted,
    /// Fails in a way no repetition fixes.
    Internal,
    /// Answers with this completion instead of recording the result.
    Answer(Box<Completion>),
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum FakeFailure {
    #[error("the fake Backend does not implement {method}")]
    NotImplemented { method: &'static str },
    #[error("scripted network failure")]
    Scripted,
}

/// A call the fake admitted, with the state its transitions move it through.
#[derive(Debug, Clone, PartialEq)]
struct StoredCall {
    call: NewCall,
    admitted_at: Ts,
    deadline: Ts,
    state: CallState,
    current_attempt: AttemptNumber,
    /// The number of the last attempt dispatched or redelivered: a retry that is scheduled and not yet
    /// dispatched is the current attempt without having begun.
    begun: u32,
    outcome: Option<Outcome>,
    /// The outcome decided while the call's attempt stops, which becomes final when it ends.
    pending_outcome: Option<Outcome>,
    cancel: Option<CancelMark>,
    /// The call's deadline was applied once, so a second deadline leaves its stopping attempt alone.
    deadline_applied: bool,
    /// When the call completed, from which its record and its result are kept for the result retention.
    completed_at: Option<Ts>,
    /// What the call keeps for the parties waiting on it once it completed.
    result: Option<StoredResult>,
    /// The group its invocation waits in while the call is `QUEUED`, and when the invocation leaves the queue.
    queued_in: Option<(GroupName, Ts)>,
    /// The Session the queued invocation avoids, and when it was queued, from which it is kept from that
    /// Session for [`AVOIDING`].
    queue_avoids: Option<(SessionId, Ts)>,
    /// The instance preference the call was queued with, and when it was queued.
    queue_prefers: Option<(ostrel_backend::types::InstancePreference, Ts)>,
    /// The groups whose queues held the invocation until its queue expiry and which moved it on.
    passed_over: Vec<GroupName>,
    /// The attempt a responder claimed; a call of the core loop has at most one.
    attempt: Option<StoredAttempt>,
    /// How many times the call's attempt was redelivered to its group.
    redeliveries: u32,
    /// How many retries the call scheduled.
    retries: u32,
    /// When the call's wait for a responder ends, while it waits.
    wait_until: Option<Ts>,
    /// The rule a Broadcast was dispatched with; `None` for a unicast call.
    collect: Option<CollectRule>,
    /// The outcome the collect rule decided for a Broadcast with the branches as they stood, fixed from then
    /// on; the call itself ends only when its stopping branches have.
    decided: Option<DecidedOutcome>,
    /// The latest progress report of any attempt of the call.
    progress: Option<Progress>,
    /// The id of the report the unicast attempt recorded last and the attempt it was reported for.
    progress_id: Option<(AttemptNumber, ReportId)>,
    /// The span id each attempt's dispatch or redelivery carried, set once per attempt, claimed or not.
    dispatched: Vec<(Branch, DispatchedAttempt)>,
    /// The branches of a Broadcast, one per group of its membership snapshot; empty for a unicast call.
    branches: Branches,
}

/// A branch of a Broadcast. The fake models its dispatch, its queue expiry, its pre-claim failures and the
/// attempt a Session claimed for it, whose result, lost lease, timeout and missed progress each end, redeliver,
/// stop or back off this branch alone, as every Backend does. A collect decision is not modelled: no branch end
/// completes the call.
#[derive(Debug, Clone, PartialEq)]
struct StoredBranch {
    state: CallState,
    current_attempt: AttemptNumber,
    retries: u32,
    redeliveries: u32,
    outcome: Option<Outcome>,
    /// The outcome decided while the branch's attempt stops, which becomes final when it ends.
    pending_outcome: Option<Outcome>,
    /// While the branch is `QUEUED`, when its invocation leaves the queue of the group named like the branch.
    queued_until: Option<Ts>,
    attempt: Option<StoredAttempt>,
    /// The id of the report the branch recorded last and the attempt it was reported for.
    progress_id: Option<(AttemptNumber, ReportId)>,
    /// The response of the attempt that won the branch; empty for a branch that did not answer.
    response: Bytes,
}

/// The branches of a Broadcast in the order of its dispatch, as every Backend keeps and reports them.
#[derive(Debug, Clone, PartialEq, Default)]
struct Branches(Vec<(GroupName, StoredBranch)>);

impl Branches {
    fn get(&self, group: &GroupName) -> Option<&StoredBranch> {
        self.0
            .iter()
            .find(|(named, _)| named == group)
            .map(|(_, branch)| branch)
    }

    fn get_mut(&mut self, group: &GroupName) -> Option<&mut StoredBranch> {
        self.0
            .iter_mut()
            .find(|(named, _)| named == group)
            .map(|(_, branch)| branch)
    }

    fn iter(&self) -> impl Iterator<Item = (&GroupName, &StoredBranch)> {
        self.0.iter().map(|(group, branch)| (group, branch))
    }

    fn values(&self) -> impl Iterator<Item = &StoredBranch> {
        self.0.iter().map(|(_, branch)| branch)
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl FromIterator<(GroupName, StoredBranch)> for Branches {
    fn from_iter<I: IntoIterator<Item = (GroupName, StoredBranch)>>(branches: I) -> Self {
        Self(branches.into_iter().collect())
    }
}

impl StoredBranch {
    fn live_attempt(&mut self) -> Option<&mut StoredAttempt> {
        self.attempt
            .as_mut()
            .filter(|attempt| attempt.record.ended_at.is_none())
    }

    fn live_attempt_numbered(&mut self, number: AttemptNumber) -> Option<&mut StoredAttempt> {
        self.live_attempt()
            .filter(|attempt| attempt.record.attempt == number)
    }

    /// The outcome the branch ends with: `source`, with the parts only a Backend knows.
    fn decided_outcome(&self, call_id: CallId, source: &Outcome) -> Outcome {
        Outcome {
            executed: source.executed().into(),
            attempts: self.current_attempt.get(),
            call_id: call_id.to_string(),
            ..source.clone()
        }
    }
}

impl StoredAttempt {
    /// Marks the attempt stopping for `reason`; one already stopping keeps the instant it started at and takes
    /// the later reason. Whether it started stopping now.
    fn stop(&mut self, reason: &str, now: Ts) -> bool {
        if let Some(stopping) = &mut self.record.stopping {
            reason.clone_into(&mut stopping.reason);
            return false;
        }
        self.record.stopping = Some(StoppingMark {
            reason: reason.to_owned(),
            since: now,
        });
        true
    }

    fn end(&mut self, outcome: Outcome, now: Ts) {
        self.record.outcome = Some(outcome);
        self.record.ended_at = Some(now);
    }
}

impl StoredCall {
    /// Keeps the span id the dispatch or redelivery of `attempt` carried.
    fn keep_span_id(&mut self, branch: &Branch, attempt: AttemptNumber, span_id: SpanId) {
        self.dispatched.push((
            branch.clone(),
            DispatchedAttempt {
                attempt,
                span_id,
                queued_at: Ts::UNIX_EPOCH,
                unclaimed_end: None,
            },
        ));
    }

    fn progress_id_of(&self, branch: &Branch) -> Option<(AttemptNumber, ReportId)> {
        match branch {
            Branch::Unicast => self.progress_id,
            Branch::Group(group) => self.branches.get(group)?.progress_id,
        }
    }

    fn record_progress_id(&mut self, branch: &Branch, recorded: (AttemptNumber, ReportId)) {
        match branch {
            Branch::Unicast => self.progress_id = Some(recorded),
            Branch::Group(group) => {
                if let Some(stored) = self.branches.get_mut(group) {
                    stored.progress_id = Some(recorded);
                }
            }
        }
    }

    fn span_id_of(&self, branch: &Branch, attempt: AttemptNumber) -> Option<SpanId> {
        self.dispatched
            .iter()
            .find(|(kept, dispatched)| kept == branch && dispatched.attempt == attempt)
            .map(|(_, dispatched)| dispatched.span_id)
    }

    fn dispatched_of(&self, branch: &Branch) -> Vec<DispatchedAttempt> {
        self.dispatched
            .iter()
            .filter(|(kept, _)| kept == branch)
            .map(|(_, dispatched)| dispatched.clone())
            .collect()
    }

    /// How many attempts the call made: up to the last one dispatched or redelivered, as an attempt that was
    /// dispatched but never claimed still ended with an outcome of its own, and a retry still waiting in
    /// backoff has not begun.
    fn attempts_made(&self) -> u32 {
        self.begun
    }

    /// Whether the call executed: a live attempt may be running the handler, so nothing but an attempt that
    /// never existed makes it `NO`.
    fn executed(&self) -> Executed {
        match self.attempt.as_ref() {
            None => Executed::No,
            Some(attempt) => attempt
                .record
                .outcome
                .as_ref()
                .map_or(Executed::Unknown, Outcome::executed),
        }
    }

    /// An outcome the fake decided for the call itself, with the parts only a Backend knows: the call id, the
    /// attempts made and whether the call executed.
    fn decided(&self, code: OutcomeCode) -> Outcome {
        self.decided_outcome(&Outcome {
            code: code.into(),
            ..Outcome::default()
        })
    }

    /// `source` as an outcome of the call rather than of one attempt.
    fn decided_outcome(&self, source: &Outcome) -> Outcome {
        Outcome {
            executed: self.executed().into(),
            attempts: self.attempts_made(),
            call_id: self.call.call_id.to_string(),
            ..source.clone()
        }
    }

    /// The first outcome decided for the call wins, so `code` becomes the pending outcome only if there is
    /// none.
    fn offer_pending(&mut self, code: OutcomeCode) {
        if self.pending_outcome.is_none() {
            self.pending_outcome = Some(self.decided(code));
        }
    }

    /// When a completed call's record and result stop being readable: the result retention its policy
    /// snapshot keeps, counted from the instant it completed. `None` while the call is not terminal.
    fn expires_at(&self) -> Option<Ts> {
        let retention = self.call.record.policy.as_ref()?.result_retention_ms;
        due_after(self.completed_at?, Duration::from_millis(retention))
    }

    fn live_attempt(&mut self) -> Option<&mut StoredAttempt> {
        self.attempt
            .as_mut()
            .filter(|attempt| attempt.record.ended_at.is_none())
    }

    /// Marks every live attempt stopping for `reason`, or gives one already stopping the later reason: the
    /// cancel each is sent, and when the stop grace of a call that bounds them runs out. A call with no live
    /// attempt stops nothing.
    fn stopping(&mut self, reason: &str, now: Ts) -> Vec<StoppedAttempt> {
        let call_id = self.call.call_id;
        let stop_grace = stop_grace_of(self);
        self.live_attempt()
            .map(|live| {
                let started = live.stop(reason, now);
                StoppedAttempt {
                    attempt: AttemptRef {
                        call_id,
                        branch: Branch::Unicast,
                        attempt: live.record.attempt,
                    },
                    node_id: live.record.node_id,
                    stop_grace_due: stop_grace
                        .filter(|_| started)
                        .and_then(|grace| due_after(now, grace)),
                }
            })
            .into_iter()
            .collect()
    }

    /// Makes `outcome` the call's final outcome and keeps it, with `response`, for the parties waiting on it
    /// until its retention has passed.
    fn complete(&mut self, outcome: Outcome, response: &Bytes, now: Ts) {
        self.state = CallState::Completed;
        self.completed_at = Some(now);
        self.pending_outcome = None;
        self.queued_in = None;
        self.result = Some(StoredResult {
            outcome: Some(outcome.clone()),
            payload: response.to_vec(),
            branches: Vec::new(),
        });
        self.outcome = Some(outcome);
    }
}

#[derive(Debug, Clone, PartialEq)]
struct StoredAttempt {
    record: AttemptRecord,
    /// The result accepted from the attempt and the answer given, so an exact replay repeats it.
    accepted: Option<(AttemptResult, Completion)>,
    /// When the attempt last reported progress, if it did.
    reported_at: Option<Ts>,
}

/// A node the fake holds, with the lease its heartbeats renew.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StoredNode {
    info: NodeInfo,
    expires_at: Ts,
}

/// A registration the fake holds, with its lease and the credits it last advertised.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StoredRegistration {
    registration: Registration,
    advertised_credits: u32,
    expires_at: Ts,
}

/// A claim made by id: what it was asked and which entries it hid.
struct FakeExpiryClaim {
    batch: u32,
    claim_ttl: Duration,
    hidden_until: Ts,
    subjects: Vec<ExpirySubject>,
}

#[derive(Default)]
struct FakeState {
    calls: Vec<FakeCall>,
    /// The audit events appended, oldest first.
    audit: Vec<AuditEvent>,
    seq: Seq,
    /// Every stored revision of each contract, oldest first, with the change sequence of its contract.
    contracts: BTreeMap<ContractPackage, (Seq, Vec<Revision>)>,
    /// The nodes that heartbeated, with their leases.
    nodes: BTreeMap<NodeId, StoredNode>,
    /// The holder of the sampler lease and when its lease ends.
    sampler: Option<(NodeId, Ts)>,
    /// What `cluster_counts` answers.
    cluster_counts: ClusterCounts,
    admitted: BTreeMap<CallId, StoredCall>,
    /// The record each claimed key holds, by op, scope hash and key hash, which outlives the call it names as a
    /// real record may outlive a call a sweep deleted.
    claims: BTreeMap<(OpId, [u8; 32], [u8; 32]), DedupRecord>,
    /// The records a test set, which `call` answers instead of the admitted call's.
    records: BTreeMap<CallId, CallRecord>,
    /// The calls whose record `call` no longer finds, as one a Backend purged after it listed it.
    lost_records: BTreeSet<CallId>,
    registrations: BTreeMap<RegId, StoredRegistration>,
    /// Registrations another operator removes just before the next `deregister` of each.
    removed_by_another_operator: BTreeSet<RegId>,
    /// The invocations each claim handed out, so a replay by claim id returns them again.
    claim_replays: BTreeMap<ClaimId, (ClaimRequest, Claimed)>,
    admit_replies: VecDeque<AdmitReply>,
    /// The gates the next `call` reads wait on, after they have read, one gate per read.
    call_holds: VecDeque<Arc<AdmitGate>>,
    branch_holds: VecDeque<Arc<AdmitGate>>,
    /// The gates the next `wait` calls wait on, before they apply, one gate per call.
    wait_holds: VecDeque<Arc<AdmitGate>>,
    /// The number of entries of each `wait` request received since they were last taken.
    wait_batches: Vec<usize>,
    /// The gates the next `subscribe` calls wait on, before they subscribe, one gate per call.
    subscribe_holds: VecDeque<Arc<AdmitGate>>,
    /// The gates the next `acquire_sampler` calls wait on, after they were recorded, one gate per call.
    sampler_holds: VecDeque<Arc<AdmitGate>>,
    /// The gates the next `cluster_counts` reads wait on, after they were recorded, one gate per read.
    counts_holds: VecDeque<Arc<AdmitGate>>,
    /// The gates the next `claim_invocations` calls wait on, before they apply, one entry per call; a call with
    /// no gate passes.
    claim_holds: VecDeque<Option<Arc<AdmitGate>>>,
    /// The membership a test set for an op, which `members` answers instead of the derived one.
    members: BTreeMap<OpId, Vec<GroupInfo>>,
    /// The memberships the next `members` reads answer, one per read, before the one a test set.
    members_replies: VecDeque<Vec<GroupInfo>>,
    /// How many of the next calls of each method fail as never sent.
    /// The calls of a method that are answered normally before its scripted failures begin.
    passing: BTreeMap<FailingMethod, u32>,
    failures: BTreeMap<FailingMethod, u32>,
    dispatch_replies: VecDeque<TransitionReply>,
    /// Why the next `dispatch_and_claim` calls only dispatch, in order, whatever the registration holds.
    claim_degrades: VecDeque<NotClaimed>,
    /// The answer of every `dispatch_and_claim` that claimed, by claim id, which a repeat of the step answers
    /// again whatever became of the call.
    dispatch_claim_replays: HashMap<ClaimId, DispatchedClaim>,
    /// The gates the next `dispatch_and_claim` calls wait at, after they were recorded and before they apply.
    dispatch_claim_holds: VecDeque<Arc<AdmitGate>>,
    wait_replies: VecDeque<TransitionReply>,
    wait_answers: VecDeque<Option<WaitAnswer>>,
    resolve_replies: VecDeque<TransitionReply>,
    complete_replies: VecDeque<CompleteReply>,
    /// The claimable expiry index: the entry of each kind about each subject, and when it is due.
    expiry: HashMap<(ExpiryKind, ExpirySubject), (ExpiryId, Ts)>,
    /// For each entry a claim hides, when it was due before the claim, until when the claim hides it and which
    /// claim does. An entry whose time is no longer the hold was moved or created again since, and so is one
    /// another claim holds: an acknowledgement leaves both.
    holds: HashMap<(ExpiryKind, ExpirySubject), (Ts, Ts, ClaimId)>,
    /// The live claims reapers may repeat or release, by kind and claim id.
    expiry_claims: BTreeMap<(ExpiryKind, ClaimId), FakeExpiryClaim>,
    /// What the transitions published, in order, on the channels that carry it.
    published: Vec<(Channel, Event)>,
    /// The open subscriptions: the channels each holds, and where its events go.
    subscriptions: Vec<Subscription>,
    /// The subscriptions `end_subscriptions` ended, to tell when their subscribers let go of the stream.
    ended_subscriptions: Vec<Subscription>,
    /// The stream channels of the streaming calls.
    channels: streams::FakeChannels,
}

struct Subscription {
    channels: Vec<Channel>,
    inbox: std::sync::Weak<Mutex<SubscriberInbox>>,
}

impl Subscription {
    /// Whether the stream of the subscription is still held.
    fn is_open(&self) -> bool {
        self.inbox.strong_count() > 0
    }

    /// Delivers `event` as an adapter does: an inbox that holds `INBOX_CAPACITY` events drops its oldest, and the
    /// subscriber is never made to wait. Whether the stream is still held.
    fn deliver(&self, event: &Event) -> bool {
        let Some(inbox) = self.inbox.upgrade() else {
            return false;
        };
        let mut inbox = inbox.lock().unwrap_or_else(PoisonError::into_inner);
        if inbox.events.len() == ostrel_backend::types::INBOX_CAPACITY {
            inbox.events.pop_front();
        }
        inbox.events.push_back(event.clone());
        if let Some(waker) = inbox.waker.take() {
            waker.wake();
        }
        true
    }
}

#[derive(Default)]
struct SubscriberInbox {
    events: VecDeque<Event>,
    waker: Option<std::task::Waker>,
    /// Set by `end_subscriptions`, after which the stream yields what it holds and then `None`.
    ended: bool,
}

impl FakeState {
    /// Records what a transition published and delivers it to every open subscription that holds the channel,
    /// as a Backend does; a subscription whose stream was dropped is forgotten.
    fn publish(&mut self, channel: Channel, event: Event) {
        self.subscriptions.retain(|subscription| {
            if subscription.channels.contains(&channel) {
                subscription.deliver(&event)
            } else {
                subscription.is_open()
            }
        });
        self.published.push((channel, event));
    }
}

/// The events of one subscription, in the order they were published. It never ends on its own, as no adapter's
/// does.
struct Inbox(Arc<Mutex<SubscriberInbox>>);

impl futures_core::Stream for Inbox {
    type Item = Event;

    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Event>> {
        let mut inbox = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(event) = inbox.events.pop_front() {
            return std::task::Poll::Ready(Some(event));
        }
        if inbox.ended {
            return std::task::Poll::Ready(None);
        }
        inbox.waker = Some(context.waker().clone());
        std::task::Poll::Pending
    }
}

pub(crate) struct FakeBackend {
    clock: Arc<ManualClock>,
    state: Mutex<FakeState>,
    /// While set, `calls` answers only once the gate is released.
    calls_gate: Mutex<Option<Arc<tokio::sync::watch::Sender<bool>>>>,
    /// Whether the fake says it publishes notifications, as the adapters that do.
    notifying: std::sync::atomic::AtomicBool,
}

impl FakeBackend {
    pub(crate) fn new(clock: Arc<ManualClock>) -> Self {
        Self {
            clock,
            state: Mutex::new(FakeState::default()),
            calls_gate: Mutex::new(None),
            notifying: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// The clock the fake reads Backend time from.
    pub(crate) fn clock(&self) -> &ManualClock {
        &self.clock
    }

    /// The audit events appended so far, oldest first.
    pub(crate) fn appended_audit(&self) -> Vec<AuditEvent> {
        self.state().audit.clone()
    }

    /// From now on the fake says it publishes notifications, so nodes subscribe to channels.
    pub(crate) fn notifying(&self) {
        self.notifying
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// How many subscriptions still have a stream held by a subscriber.
    pub(crate) fn open_subscriptions(&self) -> usize {
        let mut state = self.state();
        state.subscriptions.retain(Subscription::is_open);
        state.subscriptions.len()
    }

    /// Ends every open subscription, as only a Backend that shuts down does: each stream yields `None` once it
    /// has delivered what it holds, and its subscriber is woken. No adapter's stream ends while it runs, so a
    /// test that calls this is about a subscriber's defence, not about the adapters' behaviour.
    pub(crate) fn end_subscriptions(&self) {
        self.end_every_subscription(true);
    }

    /// Ends every open subscription as `end_subscriptions` does, without waking its subscriber: the end is there
    /// for the subscriber's next poll, which something else causes, as when the end arrives together with
    /// the tick of a timer.
    pub(crate) fn end_subscriptions_unannounced(&self) {
        self.end_every_subscription(false);
    }

    /// How many of the streams `end_subscriptions` ended are still held by their subscribers.
    pub(crate) fn ended_streams_held(&self) -> usize {
        let mut state = self.state();
        state.ended_subscriptions.retain(Subscription::is_open);
        state.ended_subscriptions.len()
    }

    fn end_every_subscription(&self, announce: bool) {
        let mut state = self.state();
        let ended = std::mem::take(&mut state.subscriptions);
        for subscription in ended {
            if let Some(inbox) = subscription.inbox.upgrade() {
                let mut inbox = inbox.lock().unwrap_or_else(PoisonError::into_inner);
                inbox.ended = true;
                if announce && let Some(waker) = inbox.waker.take() {
                    waker.wake();
                }
            }
            state.ended_subscriptions.push(subscription);
        }
    }

    /// From now every `calls` waits, after it was recorded, until `release_calls`; a release that comes before
    /// the wait begins is not lost, because the gate holds its state.
    pub(crate) fn hold_calls(&self) {
        *self
            .calls_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner) =
            Some(Arc::new(tokio::sync::watch::channel(false).0));
    }

    /// Answers the `calls` held so far and every later one at once.
    pub(crate) fn release_calls(&self) {
        let gate = self
            .calls_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(gate) = gate {
            gate.send_replace(true);
        }
    }

    /// Stores `revision` as the latest revision of its contract, as an accepted push does.
    pub(crate) fn store_revision(&self, revision: Revision) {
        let mut state = self.state();
        let seq = state.seq.next().expect("the fake's change sequence fits");
        state.seq = seq;
        let entry = state
            .contracts
            .entry(revision.meta.package.clone())
            .or_default();
        entry.0 = seq;
        entry.1.push(revision);
    }

    /// The Backend no longer holds the stored revision `number` of `package`, as after a retention sweep.
    pub(crate) fn forget_revision(&self, package: &ContractPackage, number: RevisionNumber) {
        let mut state = self.state();
        if let Some((_, revisions)) = state.contracts.get_mut(package) {
            revisions.retain(|revision| revision.meta.revision != number);
        }
    }

    /// Replaces the descriptor set of the stored revision `number` of `package` with bytes that do not decode.
    pub(crate) fn corrupt_revision(&self, package: &ContractPackage, number: RevisionNumber) {
        let mut state = self.state();
        let stored = state
            .contracts
            .get_mut(package)
            .and_then(|(_, revisions)| {
                revisions
                    .iter_mut()
                    .find(|revision| revision.meta.revision == number)
            })
            .expect("the fake corrupts only stored revisions");
        stored.descriptor_set = Bytes::from_static(b"garbage");
    }

    /// The next `admit` calls are answered by `replies`, in order; later calls behave normally.
    pub(crate) fn script_admits(&self, replies: impl IntoIterator<Item = AdmitReply>) {
        self.state().admit_replies.extend(replies);
    }

    /// The next `call` read answers what it read, but only once the returned gate is released, so a test can
    /// change the Backend between the read and its answer.
    pub(crate) fn hold_next_call_read(&self) -> Arc<AdmitGate> {
        let gate = Arc::new(AdmitGate::default());
        self.state().call_holds.push_back(Arc::clone(&gate));
        gate
    }

    /// The next `wait` call is recorded, then held before it applies until the returned gate is released, so a
    /// test can let a second call run between a node's decision to wait and the wait itself.
    pub(crate) fn hold_next_wait(&self) -> Arc<AdmitGate> {
        let gate = Arc::new(AdmitGate::default());
        self.state().wait_holds.push_back(Arc::clone(&gate));
        gate
    }

    /// The next `branch_results` read answers what it read, but only once the returned gate is released, so a
    /// test can change the Backend between that read and the read of the call that follows it.
    pub(crate) fn hold_next_branch_read(&self) -> Arc<AdmitGate> {
        let gate = Arc::new(AdmitGate::default());
        self.state().branch_holds.push_back(Arc::clone(&gate));
        gate
    }

    /// The next `subscribe` waits, after it was recorded and before it subscribes, until the returned gate is
    /// released.
    pub(crate) fn hold_next_subscribe(&self) -> Arc<AdmitGate> {
        let gate = Arc::new(AdmitGate::default());
        self.state().subscribe_holds.push_back(Arc::clone(&gate));
        gate
    }

    /// The next `acquire_sampler` waits, after it was recorded and before it answers, until the returned gate is
    /// released.
    pub(crate) fn hold_next_acquire_sampler(&self) -> Arc<AdmitGate> {
        let gate = Arc::new(AdmitGate::default());
        self.state().sampler_holds.push_back(Arc::clone(&gate));
        gate
    }

    /// The next `cluster_counts` waits, after it was recorded and before it reads, until the returned gate is
    /// released.
    pub(crate) fn hold_next_cluster_counts(&self) -> Arc<AdmitGate> {
        let gate = Arc::new(AdmitGate::default());
        self.state().counts_holds.push_back(Arc::clone(&gate));
        gate
    }

    /// The `claim_invocations` call after the next `passing` ones waits, after it was recorded and before it
    /// applies, until the returned gate is released.
    pub(crate) fn hold_claim_after(&self, passing: u32) -> Arc<AdmitGate> {
        let gate = Arc::new(AdmitGate::default());
        let mut state = self.state();
        for _ in 0..passing {
            state.claim_holds.push_back(None);
        }
        state.claim_holds.push_back(Some(Arc::clone(&gate)));
        gate
    }

    /// The next `calls` calls of `method` fail as never sent; later calls answer normally.
    /// What `cluster_counts` answers from now on.
    pub(crate) fn set_cluster_counts(&self, counts: ClusterCounts) {
        self.state().cluster_counts = counts;
    }

    /// Another operator removes `reg_id` just before the next `deregister` of it, as a removal racing this one does.
    pub(crate) fn remove_before_the_next_deregister(&self, reg_id: RegId) {
        self.state().removed_by_another_operator.insert(reg_id);
    }

    pub(crate) fn fail(&self, method: FailingMethod, calls: u32) {
        self.state().failures.insert(method, calls);
    }

    /// The next `passing` calls of `method` answer normally; the `calls` after them fail as never sent.
    pub(crate) fn fail_after(&self, method: FailingMethod, passing: u32, calls: u32) {
        let mut state = self.state();
        state.passing.insert(method, passing);
        state.failures.insert(method, calls);
    }

    /// The next `dispatch` calls are answered by `replies`, in order; later calls behave normally.
    pub(crate) fn script_dispatches(&self, replies: impl IntoIterator<Item = TransitionReply>) {
        self.state().dispatch_replies.extend(replies);
    }

    /// The next `dispatch_and_claim` calls only dispatch, each for the reason given, in order; later calls
    /// decide by what the fake holds.
    pub(crate) fn script_claim_degrades(&self, because: impl IntoIterator<Item = NotClaimed>) {
        self.state().claim_degrades.extend(because);
    }

    /// The next `dispatch_and_claim` call waits, after it was recorded and before it applies, until the
    /// returned gate is released.
    pub(crate) fn hold_next_dispatch_and_claim(&self) -> Arc<AdmitGate> {
        let gate = Arc::new(AdmitGate::default());
        self.state()
            .dispatch_claim_holds
            .push_back(Arc::clone(&gate));
        gate
    }

    /// The next `wait` calls are answered by `replies`, in order; later calls behave normally.
    pub(crate) fn script_waits(&self, replies: impl IntoIterator<Item = TransitionReply>) {
        self.state().wait_replies.extend(replies);
    }

    /// The next wait entries, one answer each in the order they arrive, are answered by `answers`; a `None` lets
    /// the entry take its normal step.
    pub(crate) fn script_wait_answers(
        &self,
        answers: impl IntoIterator<Item = Option<WaitAnswer>>,
    ) {
        self.state().wait_answers.extend(answers);
    }

    /// The next `resolve` calls are answered by `replies`, in order; later calls behave normally.
    pub(crate) fn script_resolves(&self, replies: impl IntoIterator<Item = TransitionReply>) {
        self.state().resolve_replies.extend(replies);
    }

    /// The next `complete` calls are answered by `replies`, in order; later calls behave normally.
    pub(crate) fn script_completes(&self, replies: impl IntoIterator<Item = CompleteReply>) {
        self.state().complete_replies.extend(replies);
    }

    /// The groups `members` answers for `op`, instead of the ones its live registrations make.
    /// The instance preference the call was queued with, none for a call queued without one or not queued.
    pub(crate) fn queue_preference(
        &self,
        call_id: &CallId,
    ) -> Option<ostrel_backend::types::InstancePreference> {
        self.state()
            .admitted
            .get(call_id)
            .and_then(|stored| stored.queue_prefers.as_ref())
            .map(|(prefer, _queued_at)| prefer.clone())
    }

    pub(crate) fn set_members(&self, op: &OpId, groups: Vec<GroupInfo>) {
        self.state().members.insert(op.clone(), groups);
    }

    /// The next `members` reads answer `replies`, one each and in order, whatever the op; later reads answer
    /// the membership a test set or the registrations make.
    pub(crate) fn script_members(&self, replies: impl IntoIterator<Item = Vec<GroupInfo>>) {
        self.state().members_replies.extend(replies);
    }

    /// The record `call` answers for the call it is about, whatever the fake admitted: what a Backend of another
    /// version, or one whose record no longer reads, returns.
    pub(crate) fn set_record(&self, call_id: CallId, record: CallRecord) {
        self.state().records.insert(call_id, record);
    }

    /// A call `call_id` as it was admitted, to admit another like it under a new id.
    pub(crate) fn admitted_call(&self, call_id: &CallId) -> Option<NewCall> {
        self.state()
            .admitted
            .get(call_id)
            .map(|stored| stored.call.clone())
    }

    /// The collect rule decides the Broadcast now, as a Backend does when the rule holds, the deadline passes
    /// or a cancel stands: the snapshot fixes `outcome` and the branches in the order of the dispatch, a branch
    /// that has not ended with `stopping`. Nothing is announced and no branch ends.
    pub(crate) fn decide(&self, call_id: CallId, outcome: Outcome, stopping: &Outcome) {
        let mut state = self.state();
        let stored = state
            .admitted
            .get_mut(&call_id)
            .expect("a call that is decided was admitted");
        let branches = stored
            .branches
            .iter()
            .map(|(group, branch)| BranchResult {
                group: group.to_string(),
                outcome: branch.outcome.clone().or_else(|| Some(stopping.clone())),
                payload: branch.response.to_vec(),
            })
            .collect();
        stored.decided = Some(DecidedOutcome { outcome, branches });
    }

    /// As [`Self::decide`], and the call is over with `outcome`: what a Backend does once the rule holds and every
    /// branch has ended.
    pub(crate) fn decide_and_end(&self, call_id: CallId, outcome: Outcome, stopping: &Outcome) {
        self.decide(call_id, outcome.clone(), stopping);
        let now = self.clock.now();
        self.state()
            .admitted
            .get_mut(&call_id)
            .expect("a call that is decided was admitted")
            .complete(outcome, &Bytes::new(), now);
    }

    /// From now `call` finds no record of the call, though the call is still listed.
    /// Forgets every claim it could replay, as the Backend does once its replay window has ended, so a repeat of
    /// one is a new claim.
    pub(crate) fn forget_claim_replays(&self) {
        self.state().claim_replays.clear();
    }

    pub(crate) fn lose_record(&self, call_id: CallId) {
        self.state().lost_records.insert(call_id);
    }

    /// The methods received since the last call, in order.
    /// Backend time, in microseconds, as a test reads it.
    pub(crate) fn now_micros(&self) -> i64 {
        self.clock.now().unix_micros()
    }

    /// The number of entries of each `wait` request received since the last call, in order.
    pub(crate) fn take_wait_batches(&self) -> Vec<usize> {
        std::mem::take(&mut self.state().wait_batches)
    }

    pub(crate) fn take_calls(&self) -> Vec<FakeCall> {
        std::mem::take(&mut self.state().calls)
    }

    /// The admitted calls with their admission time.
    pub(crate) fn admitted(&self) -> Vec<(NewCall, Ts)> {
        self.state()
            .admitted
            .values()
            .map(|stored| (stored.call.clone(), stored.admitted_at))
            .collect()
    }

    pub(crate) fn state_of(&self, call_id: &CallId) -> Option<CallState> {
        self.state()
            .admitted
            .get(call_id)
            .map(|stored| stored.state)
    }

    pub(crate) fn outcome_of(&self, call_id: &CallId) -> Option<Outcome> {
        self.state()
            .admitted
            .get(call_id)
            .and_then(|stored| stored.outcome.clone())
    }

    /// The outcome decided for the call while its attempt stops, before it becomes final.
    pub(crate) fn pending_outcome_of(&self, call_id: &CallId) -> Option<Outcome> {
        self.state()
            .admitted
            .get(call_id)
            .and_then(|stored| stored.pending_outcome.clone())
    }

    /// What the transitions published so far, in order.
    pub(crate) fn published(&self) -> Vec<(Channel, Event)> {
        self.state().published.clone()
    }

    /// The entry of `kind` about `subject` and when it is due, while the index holds one.
    /// Moves the entry of `kind` about `subject` to `due_at`, as a transition that re-arms it does.
    #[cfg(test)]
    pub(crate) fn set_expiry_due(&self, kind: ExpiryKind, subject: &ExpirySubject, due_at: Ts) {
        if let Some((_, due)) = self.state().expiry.get_mut(&(kind, subject.clone())) {
            *due = due_at;
        }
    }

    /// Puts the entry of `kind` about `subject` in the hands of a reaper's claim, as a claim does, and answers the
    /// claim, whose acknowledgement then removes the entry.
    #[cfg(test)]
    pub(crate) fn claimed_by_a_reaper(&self, kind: ExpiryKind, subject: &ExpirySubject) -> ClaimId {
        let claim_id = ClaimId::generate();
        let mut state = self.state();
        if let Some((_, due_at)) = state.expiry.get(&(kind, subject.clone())).cloned() {
            state
                .holds
                .insert((kind, subject.clone()), (due_at, due_at, claim_id.clone()));
        }
        claim_id
    }

    pub(crate) fn expiry_entry(
        &self,
        kind: ExpiryKind,
        subject: &ExpirySubject,
    ) -> Option<(ExpiryId, Ts)> {
        self.state().expiry.get(&(kind, subject.clone())).cloned()
    }

    /// The registration the fake holds under `reg_id`, whether its lease is still live or not, with the credits
    /// it last advertised and when its lease ends.
    pub(crate) fn registration(&self, reg_id: &RegId) -> Option<(Registration, u32, Ts)> {
        self.state().registrations.get(reg_id).map(|stored| {
            (
                stored.registration.clone(),
                stored.advertised_credits,
                stored.expires_at,
            )
        })
    }

    /// The record of the attempt a responder claimed of the call, with its outcome once it ended.
    pub(crate) fn attempt_of(&self, call_id: &CallId) -> Option<AttemptRecord> {
        self.state()
            .admitted
            .get(call_id)
            .and_then(|stored| stored.attempt.as_ref())
            .map(|attempt| attempt.record.clone())
    }

    fn state(&self) -> MutexGuard<'_, FakeState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn record(&self, call: FakeCall) {
        self.state().calls.push(call);
    }

    fn refused<T>(&self, method: &'static str) -> Result<T> {
        self.record(FakeCall::Refused(method));
        Err(BackendError::Internal {
            source: Box::new(FakeFailure::NotImplemented { method }),
        })
    }

    /// `admit` as the conformance suite specifies it for calls whose quotas this fake does not enforce: it keeps them
    /// on the call it stores, which a test reads back, and a test scripts a throttle. A call that claims a key is
    /// admitted and holds the key; the fake answers no attach or conflict of its own, which a test scripts.
    fn apply_admit(&self, call: NewCall) -> Result<Admission> {
        if let Some(detail) = invalid_new_call(&call) {
            return Err(BackendError::Invalid { detail });
        }
        let admitted_at = self.clock.now();
        let mut state = self.state();
        if let Some(stored) = state.admitted.get(&call.call_id) {
            return if stored.call.is_the_same_call_as(&call) {
                Ok(Admission::Admitted {
                    call_id: call.call_id,
                    made: Made::Replay,
                    admitted_at: stored.admitted_at,
                    deadline: stored.deadline,
                })
            } else {
                Err(BackendError::Conflict {
                    detail: format!("call id {} was admitted for another call", call.call_id),
                })
            };
        }
        let call_id = call.call_id;
        let watchdog_due = due_at(admitted_at, call.dispatch_grace);
        let deadline =
            expires_at(admitted_at, call.timeout).map_err(|error| BackendError::Invalid {
                detail: error.to_string(),
            })?;
        if let Some(spec) = call.dedup {
            state.claims.insert(
                (call.op.clone(), spec.scope_hash, spec.key_hash),
                DedupRecord {
                    call_id,
                    request_hash: spec.request_hash,
                    state: DedupRecordState::InFlight,
                    admitted_at,
                    expires_at: None,
                },
            );
        }
        state.admitted.insert(
            call_id,
            StoredCall {
                call,
                admitted_at,
                deadline,
                state: CallState::Admitted,
                current_attempt: AttemptNumber::FIRST,
                begun: 0,
                outcome: None,
                pending_outcome: None,
                cancel: None,
                deadline_applied: false,
                completed_at: None,
                result: None,
                queued_in: None,
                queue_avoids: None,
                queue_prefers: None,
                passed_over: Vec::new(),
                attempt: None,
                redeliveries: 0,
                retries: 0,
                wait_until: None,
                collect: None,
                decided: None,
                progress: None,
                progress_id: None,
                dispatched: Vec::new(),
                branches: Branches::default(),
            },
        );
        schedule_call_entry(
            &mut state.expiry,
            ExpiryKind::Dispatch,
            call_id,
            watchdog_due,
        );
        schedule_call_entry(
            &mut state.expiry,
            ExpiryKind::CallDeadline,
            call_id,
            deadline,
        );
        Ok(Admission::Admitted {
            call_id,
            made: Made::New,
            admitted_at,
            deadline,
        })
    }

    /// `node_heartbeat` as the port specifies it: the node's record with a lease of `ttl`, and the `NodeLease`
    /// entry that comes due when nothing renews it.
    fn apply_node_heartbeat(&self, node: &NodeInfo, ttl: Duration) -> Result<()> {
        let now = self.clock.now();
        let mut state = self.state();
        if failing(&mut state, FailingMethod::NodeHeartbeat) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        let lease_ends = expires_at(now, ttl).map_err(|error| BackendError::Invalid {
            detail: error.to_string(),
        })?;
        state.nodes.insert(
            node.node_id,
            StoredNode {
                info: node.clone(),
                expires_at: lease_ends,
            },
        );
        schedule_node_entry(&mut state.expiry, node.node_id, lease_ends);
        Ok(())
    }

    /// `node_leave`: the node is gone now, and its `NodeLease` entry comes due at once rather than waiting out
    /// the lease it last renewed.
    fn apply_node_leave(&self, node_id: NodeId) {
        let now = self.clock.now();
        let mut state = self.state();
        state.nodes.remove(&node_id);
        let entry = (ExpiryKind::NodeLease, ExpirySubject::Node(node_id));
        if let Some((_, due_at)) = state.expiry.get_mut(&entry) {
            *due_at = (*due_at).min(now);
        }
    }

    /// `claim_expired` as the port specifies it: up to `batch` entries of `kind` that are due by Backend time,
    /// earliest first, each re-scheduled to `claim_ttl` from now so that no other reaper sees it while this one
    /// handles it, and so that it comes due again if the reaper never finishes.
    /// `claim_expired` as the port specifies it: while the claim is live a replay returns the entries
    /// it still holds and changes nothing, so the hold stays where the first claim put it; a lapsed claim is
    /// forgotten and the id claims afresh.
    fn apply_claim_expired(
        &self,
        claim_id: ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        let now = self.clock.now();
        let mut state = self.state();
        if failing(&mut state, FailingMethod::ClaimExpired) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        if batch == 0 {
            return Err(BackendError::Invalid {
                detail: "a claim of expired entries needs a batch of at least one entry".to_owned(),
            });
        }
        let hidden_until = expires_at(now, claim_ttl).map_err(|error| BackendError::Invalid {
            detail: error.to_string(),
        })?;
        state
            .expiry_claims
            .retain(|_, claim| claim.hidden_until > now);
        let key = (kind, claim_id);
        let held = match state.expiry_claims.get(&key) {
            Some(claim) if claim.batch != batch || claim.claim_ttl != claim_ttl => {
                return Err(BackendError::Invalid {
                    detail: "a claim id was sent again with another batch or claim ttl".to_owned(),
                });
            }
            Some(claim) => Some(held_by(&state, kind, claim)),
            None => None,
        };
        let repeated = held.is_some();
        let entries = match held {
            Some(subjects) => {
                let mut held: Vec<(ExpiryId, ExpirySubject)> = subjects
                    .into_iter()
                    .map(|subject| {
                        let (id, _) = state.expiry[&(kind, subject.clone())].clone();
                        (id, subject)
                    })
                    .collect();
                held.sort_by(|left, right| left.0.cmp(&right.0));
                held
            }
            None => claim_due(&state, kind, now, batch),
        };
        if !repeated {
            for (id, subject) in &entries {
                let due_at = state
                    .holds
                    .get(&(kind, subject.clone()))
                    .map_or(now, |(due_at, _, _)| *due_at);
                state
                    .expiry
                    .insert((kind, subject.clone()), (id.clone(), hidden_until));
                state.holds.insert(
                    (kind, subject.clone()),
                    (due_at, hidden_until, key.1.clone()),
                );
            }
            state.expiry_claims.insert(
                key,
                FakeExpiryClaim {
                    batch,
                    claim_ttl,
                    hidden_until,
                    subjects: entries.iter().map(|(_, subject)| subject.clone()).collect(),
                },
            );
        }
        if failing(&mut state, FailingMethod::ClaimExpiredAnswerLost) {
            return scripted(|source| BackendError::Ambiguous { source });
        }
        Ok(entries
            .into_iter()
            .map(|(id, subject)| {
                Expired::new(id, kind, subject)
                    .expect("the index pairs a kind with its own subject")
            })
            .collect())
    }

    /// `sweep` as the port specifies it for the records the core loop leaves behind: terminal calls and their
    /// results once their retention has passed, and the registrations and nodes whose leases have run out.
    /// Deleting is only an optimisation — every read already treats an expired record as absent — so a sweep
    /// of a kind the core loop never creates deletes nothing and is still a success.
    fn apply_sweep(&self, kind: SweepKind, batch: u32) -> Result<u64> {
        let now = self.clock.now();
        let mut state = self.state();
        if failing(&mut state, FailingMethod::Sweep) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        if batch == 0 {
            return Err(BackendError::Invalid {
                detail: "a sweep needs a batch of at least one record".to_owned(),
            });
        }
        let limit = usize::try_from(batch).unwrap_or(usize::MAX);
        let swept = match kind {
            SweepKind::Calls => sweep_calls(&mut state, now, limit),
            SweepKind::Results => sweep_results(&mut state, now, limit),
            SweepKind::Registrations => sweep_registrations(&mut state, now, limit),
            SweepKind::Nodes => sweep_nodes(&mut state, now, limit),
            SweepKind::Streams => streams::sweep(&mut state, now, limit),
            SweepKind::Dedup
            | SweepKind::Deks
            | SweepKind::Audit
            | SweepKind::Quotas
            | SweepKind::Revisions => 0,
        };
        Ok(u64::try_from(swept).unwrap_or(u64::MAX))
    }

    /// `members` as the port specifies it: one entry per group with live registrations serving the op, or the
    /// membership a test set for it.
    fn apply_members(&self, op: &OpId, asker: &NodeId) -> Result<Vec<GroupInfo>> {
        let now = self.clock.now();
        let mut state = self.state();
        if failing(&mut state, FailingMethod::Members) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        if let Some(groups) = state.members_replies.pop_front() {
            return Ok(groups);
        }
        if let Some(groups) = state.members.get(op) {
            return Ok(groups.clone());
        }
        Ok(derived_members(&state, op, asker, now))
    }

    /// `register` as the port specifies it: idempotent by reg id, and a re-registration re-binds the live
    /// registration to its new Session and node, takes the new capacity, labels and lease ttl and keeps the
    /// credits it advertised. Its owner, group and ops cannot change.
    fn apply_register(&self, registration: Registration) -> Result<RegId> {
        let now = self.clock.now();
        let mut state = self.state();
        if failing(&mut state, FailingMethod::Register) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        if let Some(detail) = invalid_registration(&registration) {
            return Err(BackendError::Invalid { detail });
        }
        let expires_at =
            expires_at(now, registration.lease_ttl).map_err(|error| BackendError::Invalid {
                detail: error.to_string(),
            })?;
        let live = state
            .registrations
            .get(&registration.reg_id)
            .filter(|stored| stored.expires_at > now);
        let advertised_credits = match live {
            Some(stored)
                if stored.registration.client_id != registration.client_id
                    || stored.registration.group != registration.group
                    || stored.registration.ops != registration.ops =>
            {
                return Err(BackendError::Conflict {
                    detail: format!(
                        "registration {} is live under another client, with another group or other ops",
                        registration.reg_id
                    ),
                });
            }
            Some(stored) => stored.advertised_credits,
            None => registration.capacity,
        };
        let reg_id = registration.reg_id;
        state.registrations.insert(
            reg_id,
            StoredRegistration {
                registration,
                advertised_credits,
                expires_at,
            },
        );
        Ok(reg_id)
    }

    /// `renew` as the port specifies it: one lease state per renewal, in order, and only the Session a live
    /// registration is bound to renews it.
    fn apply_renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        let now = self.clock.now();
        let mut state = self.state();
        if failing(&mut state, FailingMethod::Renew) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        let mut leases = Vec::with_capacity(regs.len());
        for renewal in regs {
            let held = state
                .registrations
                .get_mut(&renewal.reg_id)
                .filter(|stored| {
                    stored.expires_at > now && stored.registration.session_id == *session
                });
            let lease =
                match held {
                    Some(stored) => {
                        stored.expires_at = expires_at(now, stored.registration.lease_ttl)
                            .map_err(|error| BackendError::Invalid {
                                detail: error.to_string(),
                            })?;
                        stored.advertised_credits = renewal.advertised_credits;
                        LeaseState::Ok {
                            expires_at: stored.expires_at,
                        }
                    }
                    None => LeaseState::Gone,
                };
            leases.push(lease);
        }
        Ok(leases)
    }

    /// `claim_invocations` as the port specifies it: a replay by claim id returns the same invocations, and
    /// otherwise the registration's Session claims up to `max` queued invocations of its ops in its group whose
    /// queue expiry has not passed, starting an attempt for each.
    fn apply_claim(&self, request: &ClaimRequest) -> Result<Claimed> {
        let now = self.clock.now();
        let lease_expires_at =
            expires_at(now, request.lease_ttl).map_err(|error| BackendError::Invalid {
                detail: error.to_string(),
            })?;
        let mut state = self.state();
        if failing(&mut state, FailingMethod::ClaimInvocations) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        if request.max == 0 {
            return Err(BackendError::Invalid {
                detail: "a claim needs a max of at least one invocation".to_owned(),
            });
        }
        let after = request
            .continuation
            .as_ref()
            .map(|continuation| continuation_position(continuation, &request.reg_id))
            .transpose()?;
        let answer_lost = failing(&mut state, FailingMethod::ClaimAnswerLost);
        let internal = failing(&mut state, FailingMethod::ClaimInternal);
        if let Some((first, replayed)) = state.claim_replays.get(&request.claim_id) {
            if !first.is_the_same_claim_as(request) {
                return Err(BackendError::Conflict {
                    detail: "a claim id was sent again as another claim".to_owned(),
                });
            }
            if answer_lost {
                return scripted(|source| BackendError::Ambiguous { source });
            }
            return Ok(replayed.clone());
        }
        let held = state
            .registrations
            .get(&request.reg_id)
            .filter(|stored| {
                stored.expires_at > now && stored.registration.session_id == request.session_id
            })
            .map(|stored| stored.registration.clone());
        let claimed = match held {
            Some(registration) => {
                let scan = scan_queue(&state, &registration, now, request.max, after);
                let invocations = scan
                    .taken
                    .into_iter()
                    .filter_map(|(call_id, branch)| {
                        start_attempt(
                            &mut state,
                            call_id,
                            &branch,
                            &registration,
                            request,
                            (now, lease_expires_at),
                        )
                    })
                    .collect();
                let continuation = scan
                    .stopped_at
                    .map(|last| continuation_after(&registration.reg_id, last));
                Claimed {
                    invocations,
                    continuation,
                    passed_over: scan.passed_over,
                }
            }
            None => Claimed::default(),
        };
        state
            .claim_replays
            .insert(request.claim_id.clone(), (request.clone(), claimed.clone()));
        if answer_lost {
            return scripted(|source| BackendError::Ambiguous { source });
        }
        if internal {
            return scripted(|source| BackendError::Internal { source });
        }
        Ok(claimed)
    }

    /// `complete` as the port specifies it for a call with one attempt: an exact replay repeats its answer, a
    /// result after a final one is already completed, and any other result ends its attempt and completes the
    /// call with the outcome the result makes of it.
    fn apply_complete(
        &self,
        attempt_ref: &AttemptRef,
        result: AttemptResult,
        next: &Next,
    ) -> Result<Completion> {
        let now = self.clock.now();
        let mut state = self.state();
        match state.complete_replies.pop_front() {
            Some(CompleteReply::NotExecuted) => {
                return scripted(|source| BackendError::NotExecuted { source });
            }
            Some(CompleteReply::Internal) => {
                return scripted(|source| BackendError::Internal { source });
            }
            Some(CompleteReply::Answer(completion)) => return Ok(*completion),
            None => {}
        }
        if !matches!(next, Next::Final | Next::RetryAt(_)) {
            drop(state);
            return self.refused("complete with a continuation other than Final or RetryAt");
        }
        if let AttemptResult::AppError { err, retryable } = &result {
            err.app_error(*retryable)
                .map_err(|error| BackendError::Invalid {
                    detail: error.to_string(),
                })?;
        }
        if let Branch::Group(group) = &attempt_ref.branch {
            return Ok(complete_branch_attempt(
                &mut state,
                attempt_ref,
                group,
                result,
                next,
                now,
            ));
        }
        let Some(stored) = state.admitted.get_mut(&attempt_ref.call_id) else {
            return Ok(Completion::Gone);
        };
        let Some(attempt) = stored
            .attempt
            .as_mut()
            .filter(|attempt| attempt.record.attempt == attempt_ref.attempt)
        else {
            return Ok(Completion::Gone);
        };
        if let Some((accepted, completion)) = &attempt.accepted {
            return Ok(if *accepted == result {
                replayed(completion)
            } else {
                Completion::AlreadyCompleted
            });
        }
        let reported = outcome_of_result(&result, attempt.record.stopping.is_some());
        let response = response_of(&result);
        attempt.record.outcome = Some(reported.outcome.clone());
        attempt.record.ended_at = Some(now);
        if !reported.wins && attempt.record.attempt != stored.current_attempt {
            return Ok(end_alone(&mut state, attempt_ref, result, now));
        }
        if let (Next::RetryAt(retry_at), false, true) =
            (next, reported.wins, stored.pending_outcome.is_none())
        {
            let moved = back_off(&mut state, attempt_ref.call_id, *retry_at, reported.outcome);
            let completion = Completion::Accepted {
                is_final: false,
                moved,
            };
            if let Some(attempt) = state
                .admitted
                .get_mut(&attempt_ref.call_id)
                .and_then(|stored| stored.attempt.as_mut())
            {
                attempt.accepted = Some((result, completion.clone()));
            }
            return Ok(completion);
        }
        let decided = stored.decided_outcome(&reported.outcome);
        let decisive = match stored.pending_outcome.clone() {
            Some(pending) if !reported.wins => pending,
            Some(_) | None => decided,
        };
        stored.complete(decisive, &response, now);
        let completion = Completion::Accepted {
            is_final: true,
            moved: moved(
                CallState::Running,
                CallState::Completed,
                stored.outcome.clone(),
            ),
        };
        if let Some(attempt) = stored.attempt.as_mut() {
            attempt.accepted = Some((result, completion.clone()));
        }
        let call_id = attempt_ref.call_id;
        forget_completed(&mut state, call_id, attempt_ref.clone());
        Ok(completion)
    }

    /// `progress` as the port specifies it: one state per entry, in order, re-homing each live attempt to the
    /// reporting Session and node and renewing its lease. A report also moves the attempt's `Progress` entry,
    /// and a heartbeat without one leaves it where it was; a stopping attempt's entry is never moved.
    fn apply_progress(&self, entries: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        let now = self.clock.now();
        let mut state = self.state();
        if failing(&mut state, FailingMethod::Progress) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        let lease_ends = entries
            .iter()
            .map(|entry| expires_at(now, entry.lease_ttl))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|error| BackendError::Invalid {
                detail: error.to_string(),
            })?;
        let states = entries
            .iter()
            .zip(lease_ends)
            .map(|(entry, lease_expires_at)| {
                renew_attempt(&mut state, entry, lease_expires_at, now)
            })
            .collect();
        if failing(&mut state, FailingMethod::ProgressAnswerLost) {
            return scripted(|source| BackendError::Ambiguous { source });
        }
        Ok(states)
    }

    /// `dispatch_and_claim` with the loss of its answer a test scripted: the step is applied and the call
    /// answers `Ambiguous`, whether the step is new or a repeat.
    fn apply_dispatch_and_claim(
        &self,
        call_id: CallId,
        spec: &DispatchSpec,
        claim: &LocalClaim,
    ) -> Result<DispatchedClaim> {
        let answer = self.apply_dispatch_and_claim_once_per_claim(call_id, spec, claim)?;
        if failing(&mut self.state(), FailingMethod::DispatchAndClaimAnswerLost) {
            return scripted(|source| BackendError::Ambiguous { source });
        }
        Ok(answer)
    }

    /// `dispatch_and_claim` with the repeat of a claimed step answered again as the port specifies.
    fn apply_dispatch_and_claim_once_per_claim(
        &self,
        call_id: CallId,
        spec: &DispatchSpec,
        claim: &LocalClaim,
    ) -> Result<DispatchedClaim> {
        if let Some(claimed) = self
            .state()
            .dispatch_claim_replays
            .get(&claim.claim_id)
            .cloned()
        {
            return Ok(claimed);
        }
        let answer = self.dispatch_and_claim_once(call_id, spec, claim)?;
        let mut state = self.state();
        if matches!(answer, DispatchedClaim::Claimed { .. }) {
            state
                .dispatch_claim_replays
                .insert(claim.claim_id.clone(), answer.clone());
        }
        Ok(answer)
    }

    /// `dispatch_and_claim` as the port specifies it, for the rules the fake models: a scripted degrade first,
    /// then a registration that is not live for its Session, then an older invocation the registration may
    /// claim, and otherwise the dispatch followed by the claim of that one call.
    fn dispatch_and_claim_once(
        &self,
        call_id: CallId,
        spec: &DispatchSpec,
        claim: &LocalClaim,
    ) -> Result<DispatchedClaim> {
        let now = self.clock.now();
        let because = {
            let mut state = self.state();
            if failing(&mut state, FailingMethod::DispatchAndClaim) {
                return scripted(|source| BackendError::NotExecuted { source });
            }
            if let Some(scripted) = state.claim_degrades.pop_front() {
                Some(scripted)
            } else {
                let live = state
                    .registrations
                    .get(&claim.reg_id)
                    .filter(|stored| {
                        stored.expires_at > now
                            && stored.registration.session_id == claim.session_id
                    })
                    .map(|stored| stored.registration.clone());
                match live {
                    None => Some(NotClaimed::RegistrationNotLive),
                    Some(registration) => {
                        let older = scan_queue(&state, &registration, now, 1, None);
                        (!older.taken.is_empty()).then_some(NotClaimed::OlderInvocationWaits)
                    }
                }
            }
        };
        let transition = self.apply_dispatch(call_id, spec)?;
        let Some(because) = because else {
            let Transition::Applied(moved) = transition else {
                return Ok(DispatchedClaim::Dispatched {
                    transition,
                    because: NotClaimed::CallNotAdmitted,
                });
            };
            let taken = self.apply_claim(&claim.as_request())?;
            let invocation = taken
                .invocations
                .into_iter()
                .find(|invocation| invocation.attempt_ref.call_id == call_id)
                .expect(
                    "the fake's claim of a live registration with nothing older takes the call",
                );
            return Ok(DispatchedClaim::Claimed {
                moved: Moved {
                    call: CallMove {
                        entered: CallState::Running,
                        ..moved.call
                    },
                    ..moved
                },
                invocation,
            });
        };
        Ok(DispatchedClaim::Dispatched {
            transition,
            because,
        })
    }

    /// One entry of a `wait`: an `ADMITTED` or `WAITING` call waits, any other call answers `Stale`; a scripted
    /// answer, if one is queued, replaces the step.
    fn wait_entry(&self, entry: &WaitEntry) -> Result<WaitAnswer> {
        let (call, until, recheck_at) = (&entry.call, entry.until, entry.recheck_at);
        let mut state = self.state();
        if let Some(Some(answer)) = state.wait_answers.pop_front() {
            return Ok(answer);
        }
        match state.wait_replies.pop_front() {
            Some(TransitionReply::NotExecuted) => {
                return scripted(|source| BackendError::NotExecuted { source });
            }
            Some(TransitionReply::Stale) => return Ok(WaitAnswer::Stale { state: None }),
            None => {}
        }
        let Some(stored) = state
            .admitted
            .get_mut(call)
            .filter(|stored| matches!(stored.state, CallState::Admitted | CallState::Waiting))
        else {
            return Ok(WaitAnswer::Stale { state: None });
        };
        let left = stored.state;
        stored.state = CallState::Waiting;
        stored.wait_until = Some(until);
        state
            .expiry
            .remove(&(ExpiryKind::Dispatch, ExpirySubject::Call(*call)));
        schedule_call_entry(
            &mut state.expiry,
            ExpiryKind::Wait,
            *call,
            recheck_at.unwrap_or(until),
        );
        Ok(WaitAnswer::Applied(moved(left, CallState::Waiting, None)))
    }

    /// `dispatch` of a unicast call: an `ADMITTED` call becomes `QUEUED`, its `Dispatch` watchdog gives way to
    /// the `Queue` entry of the enqueued invocation.
    fn apply_dispatch(&self, call_id: CallId, spec: &DispatchSpec) -> Result<Transition> {
        let mut state = self.state();
        match state.dispatch_replies.pop_front() {
            Some(TransitionReply::NotExecuted) => {
                return scripted(|source| BackendError::NotExecuted { source });
            }
            Some(TransitionReply::Stale) => return Ok(Transition::Stale),
            None => {}
        }
        if self.dispatch_is_untimely(&state, call_id, spec) {
            return Ok(Transition::Stale);
        }
        let group = match &spec.target {
            Target::Group {
                branch: Branch::Unicast,
                group,
                ..
            } => Some(group.clone()),
            Target::Unassigned { .. } => None,
            Target::Group {
                branch: Branch::Group(branch),
                group,
                ..
            } => return self.dispatch_branch(state, call_id, branch, group, spec),
            Target::Broadcast { branches } => {
                let groups: Vec<GroupName> =
                    branches.iter().map(|branch| branch.group.clone()).collect();
                return self.dispatch_broadcast(state, call_id, &groups, spec);
            }
        };
        let Some(stored) = state.admitted.get_mut(&call_id).filter(|stored| {
            matches!(stored.state, CallState::Admitted | CallState::Waiting)
                || (stored.state == CallState::Backoff && stored.current_attempt == spec.attempt)
        }) else {
            return Ok(Transition::Stale);
        };
        let left = stored.state;
        stored.state = CallState::Queued;
        stored.current_attempt = spec.attempt;
        stored.begun = spec.attempt.get();
        stored.wait_until = None;
        stored.queued_in = group.map(|group| (group, spec.queue_expires_at));
        stored.queue_avoids = spec
            .avoid_session
            .clone()
            .map(|session| (session, self.clock.now()));
        stored.queue_prefers = spec.prefer.clone().map(|prefer| (prefer, self.clock.now()));
        stored.passed_over.clear();
        if let Target::Group { span_id, .. } | Target::Unassigned { span_id, .. } = &spec.target {
            stored.keep_span_id(&Branch::Unicast, spec.attempt, *span_id);
        }
        let attempt = attempt_ref(call_id, spec.attempt);
        state
            .expiry
            .remove(&(ExpiryKind::Dispatch, ExpirySubject::Call(call_id)));
        state
            .expiry
            .remove(&(ExpiryKind::Wait, ExpirySubject::Call(call_id)));
        state.expiry.remove(&retry_due_key(call_id));
        schedule_attempt_entry(
            &mut state.expiry,
            ExpiryKind::Queue,
            attempt,
            spec.queue_expires_at,
        );
        Ok(Transition::Applied(moved(left, CallState::Queued, None)))
    }

    /// Whether a dispatch is stale for Backend time alone: the call is at or past its deadline, or the retry the
    /// dispatched branch waits for is not due yet. A claim moves a retry's entry, so the time it was due before
    /// the claim is the retry's.
    fn dispatch_is_untimely(
        &self,
        state: &FakeState,
        call_id: CallId,
        spec: &DispatchSpec,
    ) -> bool {
        let now = self.clock.now();
        let Some(stored) = state.admitted.get(&call_id) else {
            return false;
        };
        if now >= stored.deadline {
            return true;
        }
        let (branch, backing_off) = match &spec.target {
            Target::Group {
                branch: Branch::Group(name),
                ..
            } => (
                Branch::Group(name.clone()),
                stored
                    .branches
                    .get(name)
                    .is_some_and(|stored_branch| stored_branch.state == CallState::Backoff),
            ),
            Target::Group { .. } | Target::Unassigned { .. } | Target::Broadcast { .. } => {
                (Branch::Unicast, stored.state == CallState::Backoff)
            }
        };
        let key = retry_due_key_of(call_id, &branch);
        let retry_at = state.expiry.get(&key).map(|(_, due_at)| {
            state
                .holds
                .get(&key)
                .filter(|(_, hold, _)| hold == due_at)
                .map_or(*due_at, |(before_claim, _, _)| *before_claim)
        });
        backing_off && retry_at.is_some_and(|due_at| due_at > now)
    }

    /// `dispatch` of a Broadcast: an `ADMITTED` or `WAITING` call becomes `QUEUED` with one `QUEUED` branch per
    /// group, each invocation with its own `Queue` entry.
    fn dispatch_broadcast(
        &self,
        mut state: MutexGuard<'_, FakeState>,
        call_id: CallId,
        groups: &[GroupName],
        spec: &DispatchSpec,
    ) -> Result<Transition> {
        let distinct: BTreeSet<_> = groups.iter().collect();
        let refusal = if groups.is_empty() {
            Some("dispatch of a Broadcast to no group")
        } else if spec.collect.is_none() {
            Some("dispatch of a Broadcast without a collect rule")
        } else if distinct.len() != groups.len() {
            Some("dispatch of a Broadcast to a group twice")
        } else {
            None
        };
        if let Some(why) = refusal {
            drop(state);
            return self.refused(why);
        }
        let broadcasts = state.admitted.get(&call_id).map(|stored| {
            stored.call.record.policy.as_ref().is_some_and(|policy| {
                policy.dispatch == i32::from(ostrel_gateway_proto::ostrel::Dispatch::Broadcast)
            })
        });
        if broadcasts == Some(false) {
            drop(state);
            return self.refused("dispatch of a Broadcast to a call that is not one");
        }
        let Some(stored) = state
            .admitted
            .get_mut(&call_id)
            .filter(|stored| match stored.state {
                CallState::Admitted | CallState::Waiting => spec.attempt == AttemptNumber::FIRST,
                CallState::Backoff => spec.attempt == stored.current_attempt,
                CallState::Queued | CallState::Running | CallState::Completed => false,
            })
        else {
            return Ok(Transition::Stale);
        };
        let left = stored.state;
        let retries = stored.retries;
        stored.state = CallState::Queued;
        stored.begun = spec.attempt.get();
        stored.wait_until = None;
        stored.collect = spec.collect;
        if let Target::Broadcast { branches } = &spec.target {
            for target in branches {
                stored.keep_span_id(
                    &Branch::Group(target.group.clone()),
                    spec.attempt,
                    target.span_id,
                );
            }
        }
        stored.branches = groups
            .iter()
            .map(|group| {
                (
                    group.clone(),
                    StoredBranch {
                        state: CallState::Queued,
                        current_attempt: spec.attempt,
                        retries,
                        redeliveries: 0,
                        outcome: None,
                        pending_outcome: None,
                        queued_until: Some(spec.queue_expires_at),
                        attempt: None,
                        progress_id: None,
                        response: Bytes::new(),
                    },
                )
            })
            .collect();
        state
            .expiry
            .remove(&(ExpiryKind::Dispatch, ExpirySubject::Call(call_id)));
        state
            .expiry
            .remove(&(ExpiryKind::Wait, ExpirySubject::Call(call_id)));
        state
            .expiry
            .remove(&retry_due_key_of(call_id, &Branch::Unicast));
        for group in groups {
            schedule_attempt_entry(
                &mut state.expiry,
                ExpiryKind::Queue,
                branch_attempt_ref(call_id, group, spec.attempt),
                spec.queue_expires_at,
            );
        }
        Ok(Transition::Applied(moved(left, CallState::Queued, None)))
    }

    /// `dispatch` of a branch that backed off for a retry, to its own group: only that branch is queued again.
    fn dispatch_branch(
        &self,
        mut state: MutexGuard<'_, FakeState>,
        call_id: CallId,
        branch: &GroupName,
        group: &GroupName,
        spec: &DispatchSpec,
    ) -> Result<Transition> {
        let is_broadcast = state
            .admitted
            .get(&call_id)
            .is_none_or(|stored| !stored.branches.is_empty());
        if !is_broadcast {
            drop(state);
            return self
                .refused("dispatch to the group of a branch of a call that is not a Broadcast");
        }
        if branch != group {
            drop(state);
            return self.refused("dispatch of a branch to a group other than its own");
        }
        let Some(stored) = state.admitted.get_mut(&call_id) else {
            return Ok(Transition::Stale);
        };
        let Some(stored_branch) = stored.branches.get_mut(branch).filter(|stored_branch| {
            stored_branch.state == CallState::Backoff
                && stored_branch.current_attempt == spec.attempt
        }) else {
            return Ok(Transition::Stale);
        };
        stored_branch.state = CallState::Queued;
        stored_branch.queued_until = Some(spec.queue_expires_at);
        if let Target::Group { span_id, .. } = &spec.target {
            stored.keep_span_id(&Branch::Group(branch.clone()), spec.attempt, *span_id);
        }
        let left = stored.state;
        stored.state = derived_state(&stored.branches, left);
        stored.begun = stored.begun.max(spec.attempt.get());
        let entered = stored.state;
        state
            .expiry
            .remove(&retry_due_key_of(call_id, &Branch::Group(branch.clone())));
        schedule_attempt_entry(
            &mut state.expiry,
            ExpiryKind::Queue,
            branch_attempt_ref(call_id, branch, spec.attempt),
            spec.queue_expires_at,
        );
        Ok(Transition::Applied(moved(left, entered, None)))
    }

    /// The end of a wait: it applies only to a call that waits, once Backend time has reached the end of its
    /// wait and while it is before the deadline, and then ends the call `NO_RESPONDERS`.
    fn expire_wait(
        &self,
        state: MutexGuard<'_, FakeState>,
        resolve: &Resolve,
        now: Ts,
    ) -> Result<Transition> {
        let ResolveTarget::Call(call_id) = &resolve.target else {
            drop(state);
            return self.refused("the end of a wait of something other than a call");
        };
        let due_attempt = state
            .admitted
            .get(call_id)
            .filter(|stored| {
                stored.state == CallState::Waiting
                    && stored.wait_until.is_some_and(|until| now >= until)
                    && now < stored.deadline
            })
            .map(|stored| stored.current_attempt);
        drop(state);
        let Some(attempt) = due_attempt else {
            return Ok(Transition::Stale);
        };
        self.apply_resolve(&Resolve {
            reason: ResolveReason::Fail {
                outcome: Outcome {
                    code: OutcomeCode::NoResponders.into(),
                    ..Outcome::default()
                },
            },
            target: ResolveTarget::Unclaimed {
                call_id: *call_id,
                attempt,
            },
            next: resolve.next.clone(),
        })
    }

    /// `resolve` of the outcomes the core decides for a call no responder claimed: a pre-claim failure of the
    /// call, and the expiry of its queued invocation, which only applies while Backend time is before the
    /// deadline.
    fn apply_resolve(&self, resolve: &Resolve) -> Result<Transition> {
        let now = self.clock.now();
        let mut state = self.state();
        if let Some(scripted) = scripted_resolve(&mut state) {
            return scripted;
        }
        if matches!(resolve.reason, ResolveReason::WaitExpired) {
            return self.expire_wait(state, resolve, now);
        }
        if let Some(why) = refusal_of(resolve) {
            drop(state);
            return self.refused(why);
        }
        if let Some(ended) = streams::resolve_end_of(&mut state, resolve, now) {
            return ended;
        }
        if let Some(reselected) = resolve_reselection(&mut state, resolve, now) {
            return reselected;
        }
        if let Some(branch) = branch_ended_unclaimed(&state, resolve) {
            return Ok(resolve_branch(&mut state, &branch, &resolve.next, now));
        }
        if failure_of_an_attempt_that_cannot_fail(&state, resolve, now) {
            return Ok(Transition::Stale);
        }
        if let (ResolveReason::AttemptLost, ResolveTarget::Attempt(attempt)) =
            (&resolve.reason, &resolve.target)
        {
            return Ok(resolve_attempt_lost(
                &mut state,
                attempt,
                &resolve.next,
                now,
            ));
        }
        if let (Some(timer), ResolveTarget::Attempt(attempt)) =
            (stop_timer_of(&resolve.reason), &resolve.target)
        {
            return Ok(resolve_stop_of_attempt(
                &mut state,
                attempt,
                &resolve.next,
                now,
                timer,
            ));
        }
        if let Next::RetryAt(retry_at) = &resolve.next {
            return Ok(resolve_retry(&mut state, resolve, *retry_at, now));
        }
        if !matches!(resolve.next, Next::Final) {
            drop(state);
            return self.refused("resolve with a continuation other than Final or RetryAt");
        }
        if let Some(failed) = resolve_failure_of_a_live_attempt(&mut state, resolve, now) {
            return Ok(failed);
        }
        let (outcome, queued_attempt) = match (&resolve.reason, &resolve.target) {
            (
                ResolveReason::Fail { outcome },
                ResolveTarget::Unclaimed { .. } | ResolveTarget::Call(_),
            ) => (outcome, None),
            (ResolveReason::QueueExpired { outcome }, ResolveTarget::Attempt(attempt)) => {
                (outcome, Some(attempt))
            }
            (ResolveReason::Deadline, ResolveTarget::Call(call_id)) => {
                return Ok(resolve_deadline(&mut state, *call_id, now));
            }
            (ResolveReason::StopGraceExpired, ResolveTarget::Attempt(attempt)) => {
                return Ok(resolve_stop_grace(&mut state, attempt, now));
            }
            _ => {
                drop(state);
                return self.refused(
                    "resolve of something other than a deadline, a stop grace, a lost attempt lease or a unicast pre-claim outcome",
                );
            }
        };
        Ok(complete_by_resolve(
            &mut state,
            &resolve.target,
            outcome,
            queued_attempt,
            now,
        ))
    }

    /// A read of a call's record, which a test may fail, hold or lose.
    async fn read_record(&self, id: &CallId, method: FailingMethod) -> Result<Option<CallRecord>> {
        if failing(&mut self.state(), method) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        let read = if self.state().lost_records.contains(id) {
            None
        } else {
            self.stored_record(id)
        };
        let hold = self.state().call_holds.pop_front();
        if let Some(gate) = hold {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        Ok(read)
    }

    /// The call as the port returns it: the record a test set, else the admitted call's, which has exactly one
    /// branch because it is unicast.
    fn stored_record(&self, call_id: &CallId) -> Option<CallRecord> {
        let state = self.state();
        if let Some(record) = state.records.get(call_id) {
            return Some(record.clone());
        }
        let stored = state.admitted.get(call_id)?;
        Some(CallRecord {
            forwarded_token: stored
                .call
                .forwarded_token
                .clone()
                .filter(|_| !stored.state.is_terminal()),
            init: stored.call.record.clone(),
            dedup: None,
            admitted_at: stored.admitted_at,
            deadline: stored.deadline,
            wait_until: stored.wait_until,
            span_id: stored.call.span_id,
            state: stored.state,
            cancel: stored.cancel.clone(),
            collect: stored.collect,
            branches: if stored.branches.is_empty() {
                vec![BranchRecord {
                    scheduled_retries: Vec::new(),
                    dispatched: stored.dispatched_of(&Branch::Unicast),
                    queued_group: stored.queued_in.as_ref().map(|(group, _)| group.clone()),
                    passed_over: stored.passed_over.clone(),
                    branch: Branch::Unicast,
                    state: stored.state,
                    current_attempt: stored.current_attempt,
                    retries: stored.retries,
                    redeliveries: stored.redeliveries,
                    pending_outcome: stored.pending_outcome.clone(),
                    outcome: stored.outcome.clone(),
                    attempts: stored
                        .attempt
                        .iter()
                        .map(|attempt| attempt.record.clone())
                        .collect(),
                }]
            } else {
                stored
                    .branches
                    .iter()
                    .map(|(group, branch)| BranchRecord {
                        scheduled_retries: Vec::new(),
                        dispatched: stored.dispatched_of(&Branch::Group(group.clone())),
                        queued_group: branch.queued_until.map(|_| group.clone()),
                        passed_over: Vec::new(),
                        branch: Branch::Group(group.clone()),
                        state: branch.state,
                        current_attempt: branch.current_attempt,
                        retries: branch.retries,
                        redeliveries: branch.redeliveries,
                        pending_outcome: branch.pending_outcome.clone(),
                        outcome: branch.outcome.clone(),
                        attempts: branch
                            .attempt
                            .iter()
                            .map(|attempt| attempt.record.clone())
                            .collect(),
                    })
                    .collect()
            },
            decided_outcome: stored.decided.clone(),
            progress: stored.progress.clone(),
            outcome: stored.outcome.clone(),
            expires_at: stored.expires_at(),
        })
    }
}

/// A result that does not win, from an attempt that is no longer the current one, ends only that attempt: the
/// call goes on to the attempt it scheduled, unless it was only waiting for this one to end.
fn end_alone(
    state: &mut FakeState,
    attempt_ref: &AttemptRef,
    result: AttemptResult,
    now: Ts,
) -> Completion {
    let call_id = attempt_ref.call_id;
    let stored = state
        .admitted
        .get_mut(&call_id)
        .expect("a call that answered has a record");
    let left = stored.state;
    let completion = match stored.pending_outcome.clone() {
        Some(pending) => {
            stored.complete(pending, &Bytes::new(), now);
            Completion::Accepted {
                is_final: true,
                moved: moved(left, CallState::Completed, stored.outcome.clone()),
            }
        }
        None => Completion::Accepted {
            is_final: false,
            moved: moved(left, left, None),
        },
    };
    if let Some(attempt) = stored.attempt.as_mut() {
        attempt.accepted = Some((result, completion.clone()));
    }
    if matches!(completion, Completion::Accepted { is_final: true, .. }) {
        forget_completed(state, call_id, attempt_ref.clone());
    } else {
        state.expiry.remove(&(
            ExpiryKind::AttemptLease,
            ExpirySubject::Attempt(attempt_ref.clone()),
        ));
    }
    completion
}

/// The stop reason a call's own deadline gives the attempt it stops.
const DEADLINE: &str = "DEADLINE";

/// `resolve(Deadline)` of a unicast call: a call with no live attempt completes `DEADLINE_EXCEEDED`, a running
/// one keeps running with that outcome pending while its attempt stops. Applied once, and only from the instant
/// the Backend's own clock has reached the deadline.
fn resolve_deadline(state: &mut FakeState, call_id: CallId, now: Ts) -> Transition {
    let Some(stored) = state.admitted.get_mut(&call_id) else {
        return Transition::Stale;
    };
    if stored.state.is_terminal() || now < stored.deadline {
        return Transition::Stale;
    }
    if stored.state != CallState::Running && stored.live_attempt().is_none() {
        let attempt = attempt_ref(call_id, stored.current_attempt);
        let outcome = stored.decided(OutcomeCode::DeadlineExceeded);
        let left = stored.state;
        stored.complete(outcome, &Bytes::new(), now);
        let ended = moved(left, CallState::Completed, stored.outcome.clone());
        forget_completed(state, call_id, attempt);
        return Transition::Applied(ended);
    }
    if stored.deadline_applied {
        return Transition::Stale;
    }
    stored.deadline_applied = true;
    stored.offer_pending(OutcomeCode::DeadlineExceeded);
    let waiting = stored.state != CallState::Running;
    stored.state = CallState::Running;
    stored.queued_in = None;
    if waiting {
        state.expiry.remove(&retry_due_key(call_id));
    }
    state
        .expiry
        .remove(&(ExpiryKind::CallDeadline, ExpirySubject::Call(call_id)));
    stop_live_attempt(state, call_id, DEADLINE, now);
    publish_call_changed(state, call_id, CallState::Running);
    Transition::Applied(moved(CallState::Running, CallState::Running, None))
}

/// Whether a stopping attempt has been stopping longer than the grace its call allows it.
fn gone_by(attempt: &StoredAttempt, stop_grace: Duration, now: Ts) -> bool {
    attempt
        .record
        .stopping
        .as_ref()
        .and_then(|stopping| due_after(stopping.since, stop_grace))
        .is_some_and(|due| now >= due)
}

/// The timer that stops a running attempt on its own, and the reason the stopped attempt is given.
struct AttemptStopTimer {
    kind: ExpiryKind,
    reason: &'static str,
    /// When the timer falls due for a claimed attempt that last reported progress at the second instant, if
    /// ever.
    due: fn(&CallRecordInit, Ts, Option<Ts>) -> Option<Ts>,
}

const ATTEMPT_TIMED_OUT: AttemptStopTimer = AttemptStopTimer {
    kind: ExpiryKind::AttemptTimeout,
    reason: "ATTEMPT_TIMEOUT",
    due: |record, claimed_at, _reported_at| {
        let allowed = record
            .policy
            .as_ref()
            .and_then(|policy| policy.attempt_timeout_ms)
            .map(Duration::from_millis)?;
        due_after(claimed_at, allowed)
    },
};

const PROGRESS_MISSED: AttemptStopTimer = AttemptStopTimer {
    kind: ExpiryKind::Progress,
    reason: "PROGRESS_TIMEOUT",
    due: |record, claimed_at, reported_at| {
        due_after(
            reported_at.unwrap_or(claimed_at),
            progress_interval(record)?,
        )
    },
};

fn stop_timer_of(reason: &ResolveReason) -> Option<&'static AttemptStopTimer> {
    if matches!(reason, ResolveReason::AttemptTimedOut) {
        Some(&ATTEMPT_TIMED_OUT)
    } else if matches!(reason, ResolveReason::ProgressMissed) {
        Some(&PROGRESS_MISSED)
    } else {
        None
    }
}

/// `resolve` of a timer that stops a running attempt: an attempt whose timer is due starts stopping and stays
/// live. With `Stop` its call keeps running with the outcome pending; with `StopAndRetryAt` the attempt also
/// stops being the current one, and its call waits in `BACKOFF` for the next.
fn resolve_stop_of_attempt(
    state: &mut FakeState,
    attempt: &AttemptRef,
    next: &Next,
    now: Ts,
    timer: &AttemptStopTimer,
) -> Transition {
    let call_id = attempt.call_id;
    let timeout = (timer.kind, ExpirySubject::Attempt(attempt.clone()));
    if let Branch::Group(group) = &attempt.branch {
        return resolve_stop_of_branch_attempt(state, attempt, group, next, now, timer);
    }
    let Some(stored) = state.admitted.get_mut(&call_id) else {
        return Transition::Stale;
    };
    let current = stored.current_attempt == attempt.attempt;
    let timed_out = stored
        .attempt
        .as_ref()
        .filter(|live| {
            live.record.ended_at.is_none()
                && live.record.attempt == attempt.attempt
                && live.record.stopping.is_none()
        })
        .and_then(|live| {
            (timer.due)(
                &stored.call.record,
                live.record.claimed_at,
                live.reported_at,
            )
        })
        .is_some_and(|due| now >= due);
    if stored.state.is_terminal() || !timed_out {
        return Transition::Stale;
    }
    match next {
        Next::Stop { pending_outcome } => {
            let left = stored.state;
            if stored.pending_outcome.is_none() {
                stored.pending_outcome = Some(stored.decided_outcome(pending_outcome));
            }
            state.expiry.remove(&timeout);
            stop_live_attempt(state, call_id, timer.reason, now);
            publish_call_changed(state, call_id, left);
            Transition::Applied(moved(left, left, None))
        }
        Next::StopAndRetryAt(retry_at) if current => {
            let lease = (
                ExpiryKind::AttemptLease,
                ExpirySubject::Attempt(attempt.clone()),
            );
            let held = state.expiry.get(&lease).cloned();
            state.expiry.remove(&timeout);
            stop_live_attempt(state, call_id, timer.reason, now);
            let ended = back_off(
                state,
                call_id,
                *retry_at,
                Outcome {
                    code: OutcomeCode::DeadlineExceeded.into(),
                    ..Outcome::default()
                },
            );
            if let Some(held) = held {
                state.expiry.insert(lease, held);
            }
            Transition::Applied(ended)
        }
        Next::Final | Next::RetryAt(_) | Next::Redeliver { .. } | Next::StopAndRetryAt(_) => {
            Transition::Stale
        }
    }
}

/// `resolve(StopGraceExpired)`: an attempt that has been stopping longer than its call's stop grace counts as
/// gone, and the outcome its call had pending becomes final.
fn resolve_stop_grace(state: &mut FakeState, attempt: &AttemptRef, now: Ts) -> Transition {
    let call_id = attempt.call_id;
    if attempt.branch != Branch::Unicast {
        return Transition::Stale;
    }
    let gave_up = state.admitted.get_mut(&call_id).and_then(|stored| {
        let stop_grace = stop_grace_of(stored)?;
        let pending = stored.pending_outcome.clone()?;
        let of_attempt = as_attempt_outcome(&pending);
        stored
            .live_attempt()
            .filter(|live| live.record.attempt == attempt.attempt)
            .filter(|live| gone_by(live, stop_grace, now))
            .map(|live| live.end(of_attempt, now))?;
        stored.complete(pending, &Bytes::new(), now);
        Some(moved(
            CallState::Running,
            CallState::Completed,
            stored.outcome.clone(),
        ))
    });
    let Some(ended) = gave_up else {
        return Transition::Stale;
    };
    forget_completed(state, call_id, attempt.clone());
    Transition::Applied(ended)
}

/// `resolve(AttemptLost)`: a live attempt whose lease has run out ends without a result. What that does to
/// its call follows the completion rule of the end of any attempt: a pending outcome becomes final, an attempt
/// that is no longer the current one ends only itself, and the current attempt's end follows the continuation:
/// `RESPONDER_LOST`, a wait in `BACKOFF` for the retry, or the next attempt queued again at once in the group
/// the attempt was claimed from. Only from the instant the Backend's own clock has reached the lease.
fn resolve_attempt_lost(
    state: &mut FakeState,
    attempt: &AttemptRef,
    next: &Next,
    now: Ts,
) -> Transition {
    let call_id = attempt.call_id;
    if let Branch::Group(group) = &attempt.branch {
        return resolve_branch_attempt_lost(state, attempt, group, next, now);
    }
    let Some(stored) = state.admitted.get_mut(&call_id) else {
        return Transition::Stale;
    };
    let left = stored.state;
    let current = stored.current_attempt == attempt.attempt;
    let pending = stored.pending_outcome.clone();
    let decisive = pending
        .clone()
        .unwrap_or_else(|| stored.decided(OutcomeCode::ResponderLost));
    let of_attempt = as_attempt_outcome(&decisive);
    let Some(group) = stored
        .live_attempt()
        .filter(|live| live.record.attempt == attempt.attempt)
        .filter(|live| now >= live.record.lease_expires_at)
        .map(|live| {
            live.end(of_attempt, now);
            live.record.group.clone()
        })
    else {
        return Transition::Stale;
    };
    if pending.is_some() || (current && matches!(next, Next::Final)) {
        stored.complete(decisive, &Bytes::new(), now);
        let ended = moved(left, CallState::Completed, stored.outcome.clone());
        forget_completed(state, call_id, attempt.clone());
        return Transition::Applied(ended);
    }
    if !current {
        for kind in [
            ExpiryKind::AttemptLease,
            ExpiryKind::AttemptTimeout,
            ExpiryKind::StopGrace,
        ] {
            state
                .expiry
                .remove(&(kind, ExpirySubject::Attempt(attempt.clone())));
        }
        return Transition::Applied(moved(left, left, None));
    }
    match next {
        Next::RetryAt(retry_at) => Transition::Applied(back_off(
            state,
            call_id,
            *retry_at,
            Outcome {
                code: OutcomeCode::ResponderLost.into(),
                ..Outcome::default()
            },
        )),
        Next::Redeliver {
            queue_expires_at,
            span_id,
        } => {
            let following = AttemptNumber::try_from(stored.current_attempt.get() + 1)
                .expect("the number after an attempt is not zero");
            stored.keep_span_id(&Branch::Unicast, following, *span_id);
            stored.redeliveries += 1;
            stored.current_attempt = following;
            stored.begun = following.get();
            stored.state = CallState::Queued;
            stored.attempt = None;
            stored.queued_in = Some((group, *queue_expires_at));
            stored.queue_avoids = None;
            stored.queue_prefers = None;
            stored.passed_over.clear();
            state.expiry.remove(&(
                ExpiryKind::AttemptLease,
                ExpirySubject::Attempt(attempt.clone()),
            ));
            schedule_attempt_entry(
                &mut state.expiry,
                ExpiryKind::Queue,
                attempt_ref(call_id, following),
                *queue_expires_at,
            );
            Transition::Applied(moved(left, CallState::Queued, None))
        }
        Next::Final | Next::Stop { .. } | Next::StopAndRetryAt(_) => Transition::Stale,
    }
}

/// A branch's current attempt ended, and the branch waits in `BACKOFF` until `retry_at` for the next one.
fn back_off_branch(state: &mut FakeState, call_id: CallId, group: &GroupName, retry_at: Ts) {
    if let Some(branch) = branch_mut(state, call_id, group) {
        branch.state = CallState::Backoff;
        branch.retries += 1;
        branch.current_attempt = AttemptNumber::try_from(branch.current_attempt.get() + 1)
            .expect("the number after an attempt is not zero");
        branch.queued_until = None;
    }
    let id = ExpiryId::try_from(format!("{call_id}|{group}")).expect("a call id is never empty");
    state.expiry.insert(
        retry_due_key_of(call_id, &Branch::Group(group.clone())),
        (id, retry_at),
    );
}

/// What a branch that backed off for `retry_at` after an attempt that ended with `outcome` answers: the retry is
/// the attempt after the one that ended.
fn retry_led_to(ended: AttemptNumber, outcome: Outcome, retry_at: Ts) -> LedTo {
    LedTo::Retry {
        outcome,
        attempt: AttemptNumber::try_from(ended.get() + 1)
            .expect("the number after an attempt is not zero"),
        at: retry_at,
    }
}

/// The outcome of an attempt that was stopped for `reason` and retried.
fn outcome_of_stop(reason: &str) -> Outcome {
    let code = match reason {
        "ATTEMPT_TIMEOUT" => OutcomeCode::DeadlineExceeded,
        "PROGRESS_TIMEOUT" => OutcomeCode::ResponderFailed,
        _ => OutcomeCode::Cancelled,
    };
    Outcome {
        code: code.into(),
        ..Outcome::default()
    }
}

/// A branch ends with `outcome`. The call it belongs to is left for the collect decision the fake does not make.
fn end_branch(state: &mut FakeState, call_id: CallId, group: &GroupName, outcome: Outcome) {
    if let Some(branch) = branch_mut(state, call_id, group) {
        branch.state = CallState::Completed;
        branch.outcome = Some(outcome);
        branch.pending_outcome = None;
        branch.queued_until = None;
    }
    state
        .expiry
        .remove(&retry_due_key_of(call_id, &Branch::Group(group.clone())));
}

fn branch_mut<'a>(
    state: &'a mut FakeState,
    call_id: CallId,
    group: &GroupName,
) -> Option<&'a mut StoredBranch> {
    state
        .admitted
        .get_mut(&call_id)
        .and_then(|stored| stored.branches.get_mut(group))
}

/// The call's state after one of its branches moved, and the state it left.
fn settle_call_state(state: &mut FakeState, call_id: CallId) -> (CallState, CallState) {
    let stored = state
        .admitted
        .get_mut(&call_id)
        .expect("a call whose branch moved was admitted");
    let left = stored.state;
    stored.state = derived_state(&stored.branches, left);
    (left, stored.state)
}

/// Drops the entries that watch a live attempt.
fn forget_attempt_entries(state: &mut FakeState, attempt: &AttemptRef) {
    for kind in [
        ExpiryKind::AttemptLease,
        ExpiryKind::AttemptTimeout,
        ExpiryKind::Progress,
        ExpiryKind::StopGrace,
    ] {
        state
            .expiry
            .remove(&(kind, ExpirySubject::Attempt(attempt.clone())));
    }
}

/// `complete` of the attempt a Session claimed for one branch: a replay repeats its answer, a result that wins
/// ends the branch with it, the current attempt's other results follow the continuation, and an older attempt
/// ends only itself. Only that branch moves.
fn complete_branch_attempt(
    state: &mut FakeState,
    attempt_ref: &AttemptRef,
    group: &GroupName,
    result: AttemptResult,
    next: &Next,
    now: Ts,
) -> Completion {
    let call_id = attempt_ref.call_id;
    let Some(branch) = branch_mut(state, call_id, group) else {
        return Completion::Gone;
    };
    let current = branch.current_attempt == attempt_ref.attempt;
    let pending = branch.pending_outcome.clone();
    let branch_ended = branch.outcome.is_some();
    let Some(made) = branch
        .attempt
        .as_mut()
        .filter(|made| made.record.attempt == attempt_ref.attempt)
    else {
        return Completion::Gone;
    };
    if let Some((accepted, completion)) = &made.accepted {
        return if *accepted == result {
            replayed(completion)
        } else {
            Completion::AlreadyCompleted
        };
    }
    if branch_ended {
        return Completion::AlreadyCompleted;
    }
    let reported = outcome_of_result(&result, made.record.stopping.is_some());
    let reported_wins = reported.wins;
    made.record.outcome = Some(reported.outcome.clone());
    made.record.ended_at = Some(now);
    forget_attempt_entries(state, attempt_ref);
    if !reported.wins && !current {
        return branch_answered(state, call_id, group, attempt_ref, result, LedTo::Nothing);
    }
    let mut led_to = LedTo::Nothing;
    let decisive = match (reported.wins, pending, next) {
        (false, Some(pending), _) => Some(pending),
        (false, None, Next::RetryAt(retry_at)) => {
            led_to = retry_led_to(attempt_ref.attempt, reported.outcome, *retry_at);
            back_off_branch(state, call_id, group, *retry_at);
            None
        }
        (true, _, _) | (false, None, _) => Some(reported.outcome),
    };
    if let Some(decisive) = decisive {
        let decided = branch_mut(state, call_id, group)
            .map(|branch| branch.decided_outcome(call_id, &decisive))
            .expect("the branch that answered exists");
        end_branch(state, call_id, group, decided);
        if reported_wins && let Some(branch) = branch_mut(state, call_id, group) {
            branch.response = response_of(&result);
        }
    }
    branch_answered(state, call_id, group, attempt_ref, result, led_to)
}

/// Records the answer given to a result of a branch's attempt, so that sending it again repeats it.
fn branch_answered(
    state: &mut FakeState,
    call_id: CallId,
    group: &GroupName,
    attempt_ref: &AttemptRef,
    result: AttemptResult,
    led_to: LedTo,
) -> Completion {
    let (left, entered) = settle_call_state(state, call_id);
    let mut answered = moved(left, entered, None);
    answered.call.led_to = led_to;
    let completion = Completion::Accepted {
        is_final: false,
        moved: answered,
    };
    if let Some(made) = branch_mut(state, call_id, group).and_then(|branch| {
        branch
            .attempt
            .as_mut()
            .filter(|made| made.record.attempt == attempt_ref.attempt)
    }) {
        made.accepted = Some((result, completion.clone()));
    }
    completion
}

/// `resolve(AttemptLost)` of an attempt of one branch: the rule of a unicast call's lost attempt, applied to
/// that branch alone. A redelivery queues the branch's next attempt in its group.
fn resolve_branch_attempt_lost(
    state: &mut FakeState,
    attempt: &AttemptRef,
    group: &GroupName,
    next: &Next,
    now: Ts,
) -> Transition {
    let call_id = attempt.call_id;
    let Some(branch) = branch_mut(state, call_id, group) else {
        return Transition::Stale;
    };
    let current = branch.current_attempt == attempt.attempt;
    let pending = branch.pending_outcome.clone();
    let lost = Outcome {
        code: OutcomeCode::ResponderLost.into(),
        ..Outcome::default()
    };
    let mut led_to = LedTo::Nothing;
    let decisive = pending.clone().unwrap_or_else(|| lost.clone());
    let decided = branch.decided_outcome(call_id, &decisive);
    let Some(live) = branch
        .live_attempt_numbered(attempt.attempt)
        .filter(|live| now >= live.record.lease_expires_at)
    else {
        return Transition::Stale;
    };
    live.end(as_attempt_outcome(&decisive), now);
    forget_attempt_entries(state, attempt);
    if pending.is_some() || (current && matches!(next, Next::Final)) {
        end_branch(state, call_id, group, decided);
    } else if current {
        match next {
            Next::RetryAt(retry_at) => {
                led_to = retry_led_to(attempt.attempt, lost, *retry_at);
                back_off_branch(state, call_id, group, *retry_at);
            }
            Next::Redeliver {
                queue_expires_at,
                span_id,
            } => {
                let following = AttemptNumber::try_from(attempt.attempt.get() + 1)
                    .expect("the number after an attempt is not zero");
                if let Some(stored) = state.admitted.get_mut(&call_id) {
                    stored.keep_span_id(&Branch::Group(group.clone()), following, *span_id);
                }
                if let Some(branch) = branch_mut(state, call_id, group) {
                    branch.redeliveries += 1;
                    branch.current_attempt = following;
                    branch.state = CallState::Queued;
                    branch.attempt = None;
                    branch.queued_until = Some(*queue_expires_at);
                }
                schedule_attempt_entry(
                    &mut state.expiry,
                    ExpiryKind::Queue,
                    branch_attempt_ref(call_id, group, following),
                    *queue_expires_at,
                );
            }
            Next::Final | Next::Stop { .. } | Next::StopAndRetryAt(_) => {}
        }
    }
    let (left, entered) = settle_call_state(state, call_id);
    let mut applied = moved(left, entered, None);
    applied.call.led_to = led_to;
    Transition::Applied(applied)
}

/// `resolve` of a timer that stops an attempt of one branch: the rule of a unicast call's timer, applied to that
/// branch alone. The attempt stays live and stopping; the branch either keeps running with the outcome pending
/// or backs off for the retry.
fn resolve_stop_of_branch_attempt(
    state: &mut FakeState,
    attempt: &AttemptRef,
    group: &GroupName,
    next: &Next,
    now: Ts,
    timer: &AttemptStopTimer,
) -> Transition {
    let call_id = attempt.call_id;
    let Some(stored) = state.admitted.get_mut(&call_id) else {
        return Transition::Stale;
    };
    let left = stored.state;
    let init = stored.call.record.clone();
    let Some(branch) = stored.branches.get_mut(group) else {
        return Transition::Stale;
    };
    let current = branch.current_attempt == attempt.attempt;
    let due = branch
        .live_attempt_numbered(attempt.attempt)
        .filter(|live| live.record.stopping.is_none())
        .and_then(|live| (timer.due)(&init, live.record.claimed_at, live.reported_at))
        .is_some_and(|due| now >= due);
    if !due || branch.outcome.is_some() {
        return Transition::Stale;
    }
    match next {
        Next::Stop { pending_outcome } => {
            if branch.pending_outcome.is_none() {
                branch.pending_outcome = Some(branch.decided_outcome(call_id, pending_outcome));
            }
            stop_branch_attempt(state, attempt, group, timer.reason, now);
            state
                .expiry
                .remove(&(timer.kind, ExpirySubject::Attempt(attempt.clone())));
            publish_call_changed(state, call_id, left);
            Transition::Applied(moved(left, left, None))
        }
        Next::StopAndRetryAt(retry_at) if current => {
            stop_branch_attempt(state, attempt, group, timer.reason, now);
            state
                .expiry
                .remove(&(timer.kind, ExpirySubject::Attempt(attempt.clone())));
            back_off_branch(state, call_id, group, *retry_at);
            let (left, entered) = settle_call_state(state, call_id);
            let mut stopped = moved(left, entered, None);
            stopped.call.led_to =
                retry_led_to(attempt.attempt, outcome_of_stop(timer.reason), *retry_at);
            Transition::Applied(stopped)
        }
        Next::Final | Next::RetryAt(_) | Next::Redeliver { .. } | Next::StopAndRetryAt(_) => {
            Transition::Stale
        }
    }
}

/// Marks the live attempt of one branch stopping for `reason` and sends it a cancel.
fn stop_branch_attempt(
    state: &mut FakeState,
    attempt: &AttemptRef,
    group: &GroupName,
    reason: &str,
    now: Ts,
) {
    let node_id = branch_mut(state, attempt.call_id, group)
        .and_then(|branch| branch.live_attempt_numbered(attempt.attempt))
        .map(|live| {
            live.stop(reason, now);
            live.record.node_id
        });
    if let Some(node_id) = node_id {
        state.publish(
            Channel::Node(node_id),
            Event::CancelAttempt {
                attempt: attempt.clone(),
                reason: reason.to_owned(),
            },
        );
    }
}

/// Completes the call `target` names with `outcome`, as a `Final` resolve of an unclaimed call or of a queued
/// attempt does; a call that ended, or a queued attempt that no longer is the queued one, is stale.
fn complete_by_resolve(
    state: &mut FakeState,
    target: &ResolveTarget,
    outcome: &Outcome,
    queued_attempt: Option<&AttemptRef>,
    now: Ts,
) -> Transition {
    let call_id = match target {
        ResolveTarget::Attempt(attempt) => attempt.call_id,
        ResolveTarget::Call(call_id)
        | ResolveTarget::Branch { call_id, .. }
        | ResolveTarget::Unclaimed { call_id, .. } => *call_id,
    };
    let Some(stored) = state
        .admitted
        .get_mut(&call_id)
        .filter(|stored| !stored.state.is_terminal())
    else {
        return Transition::Stale;
    };
    if let Some(attempt) = queued_attempt {
        let queued = stored.state == CallState::Queued
            && attempt.attempt == stored.current_attempt
            && now < stored.deadline;
        if !queued {
            return Transition::Stale;
        }
    }
    let attempt = attempt_ref(call_id, stored.current_attempt);
    let left = stored.state;
    stored.complete(outcome.clone(), &Bytes::new(), now);
    let ended = moved(left, CallState::Completed, stored.outcome.clone());
    forget_completed(state, call_id, attempt);
    Transition::Applied(ended)
}

/// Why the fake refuses a resolution it cannot model, if it does.
fn refusal_of(resolve: &Resolve) -> Option<&'static str> {
    let stops = matches!(resolve.next, Next::Stop { .. } | Next::StopAndRetryAt(_));
    let of_an_attempt = matches!(resolve.target, ResolveTarget::Attempt(_));
    if matches!(resolve.reason, ResolveReason::AttemptLost) && of_an_attempt && stops {
        return Some("resolve of a lost attempt lease with a continuation that stops the attempt");
    }
    if matches!(
        resolve.reason,
        ResolveReason::AttemptTimedOut | ResolveReason::ProgressMissed
    ) && of_an_attempt
        && !stops
    {
        return Some("resolve of a stopping timer with a continuation that ends the attempt");
    }
    None
}

/// `resolve(Fail)` of an attempt, or of a call whose attempt is live: what the Backend does with a failure that
/// reaches a running attempt.
fn resolve_failure_of_a_live_attempt(
    state: &mut FakeState,
    resolve: &Resolve,
    now: Ts,
) -> Option<Transition> {
    let ResolveReason::Fail { outcome } = &resolve.reason else {
        return None;
    };
    match &resolve.target {
        ResolveTarget::Attempt(attempt) => {
            Some(resolve_failed_attempt(state, attempt, outcome, now))
        }
        ResolveTarget::Call(call_id) if has_live_attempt(state, *call_id) => Some(
            resolve_failed_call_of_a_live_attempt(state, *call_id, outcome, now),
        ),
        ResolveTarget::Call(_) | ResolveTarget::Branch { .. } | ResolveTarget::Unclaimed { .. } => {
            None
        }
    }
}

fn has_live_attempt(state: &mut FakeState, call_id: CallId) -> bool {
    state
        .admitted
        .get_mut(&call_id)
        .is_some_and(|stored| stored.live_attempt().is_some())
}

/// `resolve(Fail)` of a call whose attempt is live, as the Backend answers it: the failure becomes the pending
/// outcome and the live attempt is told to stop; the call completes when that attempt ends, not now.
fn resolve_failed_call_of_a_live_attempt(
    state: &mut FakeState,
    call_id: CallId,
    outcome: &Outcome,
    now: Ts,
) -> Transition {
    let Some(stored) = state
        .admitted
        .get_mut(&call_id)
        .filter(|stored| !stored.state.is_terminal())
    else {
        return Transition::Stale;
    };
    if stored.pending_outcome.is_none() {
        stored.pending_outcome = Some(stored.decided_outcome(outcome));
    }
    let left = stored.state;
    stop_live_attempt(state, call_id, outcome.code().as_str_name(), now);
    publish_call_changed(state, call_id, left);
    Transition::Applied(moved(left, left, None))
}

/// `resolve(Fail)` of one live attempt, which ends with the failure; the call it was the current attempt of
/// completes with the outcome it had pending, else with this one. Unicast calls only.
fn resolve_failed_attempt(
    state: &mut FakeState,
    attempt: &AttemptRef,
    outcome: &Outcome,
    now: Ts,
) -> Transition {
    let call_id = attempt.call_id;
    let Some(stored) = state
        .admitted
        .get_mut(&call_id)
        .filter(|_| attempt.branch == Branch::Unicast)
    else {
        return Transition::Stale;
    };
    let left = stored.state;
    let decisive = stored
        .pending_outcome
        .clone()
        .unwrap_or_else(|| stored.decided_outcome(outcome));
    let of_attempt = as_attempt_outcome(outcome);
    if stored
        .live_attempt()
        .filter(|live| live.record.attempt == attempt.attempt)
        .map(|live| live.end(of_attempt, now))
        .is_none()
    {
        return Transition::Stale;
    }
    stored.complete(decisive, &Bytes::new(), now);
    let ended = moved(left, CallState::Completed, stored.outcome.clone());
    forget_completed(state, call_id, attempt.clone());
    Transition::Applied(ended)
}

/// Whether `resolve` fails an unclaimed attempt that is no longer one the failure may end.
fn failure_of_an_attempt_that_cannot_fail(state: &FakeState, resolve: &Resolve, now: Ts) -> bool {
    let (ResolveReason::Fail { outcome }, ResolveTarget::Unclaimed { call_id, attempt }) =
        (&resolve.reason, &resolve.target)
    else {
        return false;
    };
    !unclaimed_attempt_is_failable(state, call_id, *attempt, outcome, now)
}

/// The answer a test scripted for the next `resolve`, if it scripted one.
fn scripted_resolve(state: &mut FakeState) -> Option<Result<Transition>> {
    match state.resolve_replies.pop_front()? {
        TransitionReply::NotExecuted => {
            Some(scripted(|source| BackendError::NotExecuted { source }))
        }
        TransitionReply::Stale => Some(Ok(Transition::Stale)),
    }
}

/// `resolve(QueueReselected)` as the conformance suite specifies it for a unicast call: the queued invocation
/// of the current attempt moves to the queue of `group` once its queue expiry has come and the deadline has not,
/// and the group it left is remembered.
fn resolve_reselection(
    state: &mut FakeState,
    resolve: &Resolve,
    now: Ts,
) -> Option<Result<Transition>> {
    let ResolveReason::QueueReselected {
        group,
        queue_expires_at,
    } = &resolve.reason
    else {
        return None;
    };
    Some(reselect_in(state, resolve, group, *queue_expires_at, now))
}

fn reselect_in(
    state: &mut FakeState,
    resolve: &Resolve,
    group: &GroupName,
    queue_expires_at: Ts,
    now: Ts,
) -> Result<Transition> {
    let invalid = |detail: &str| BackendError::Invalid {
        detail: detail.to_owned(),
    };
    let ResolveTarget::Attempt(attempt) = &resolve.target else {
        return Err(invalid("a reselection applies to an attempt"));
    };
    if !matches!(resolve.next, Next::Final) || attempt.branch != Branch::Unicast {
        return Err(invalid(
            "a reselection takes no continuation and moves a unicast invocation",
        ));
    }
    let Some(stored) = state.admitted.get_mut(&attempt.call_id).filter(|stored| {
        stored.state == CallState::Queued && stored.current_attempt == attempt.attempt
    }) else {
        return Ok(Transition::Stale);
    };
    let deadline = stored.deadline;
    let queued_in = stored.queued_in.clone();
    let expires_at = match &queued_in {
        Some((_, expires_at)) => Some(*expires_at),
        None => state
            .expiry
            .get(&(ExpiryKind::Queue, ExpirySubject::Attempt(attempt.clone())))
            .map(|(_, due)| *due),
    };
    if !expires_at.is_some_and(|expires_at| expires_at <= now && now < deadline) {
        return Ok(Transition::Stale);
    }
    let Some((left, _)) = queued_in else {
        return Err(invalid("the invocation waits in the unassigned queue"));
    };
    if left == *group {
        return Err(invalid("the invocation already waits in that group"));
    }
    let Some(stored) = state.admitted.get_mut(&attempt.call_id) else {
        return Ok(Transition::Stale);
    };
    stored.passed_over.push(left);
    stored.queued_in = Some((group.clone(), queue_expires_at));
    let op = stored.call.op.clone();
    state
        .holds
        .remove(&(ExpiryKind::Queue, ExpirySubject::Attempt(attempt.clone())));
    schedule_attempt_entry(
        &mut state.expiry,
        ExpiryKind::Queue,
        attempt.clone(),
        queue_expires_at,
    );
    state.publish(
        Channel::Queue {
            op: op.clone(),
            group: ostrel_backend::types::QueueGroup::Group(group.clone()),
        },
        Event::Enqueued {
            op,
            group: ostrel_backend::types::QueueGroup::Group(group.clone()),
        },
    );
    Ok(Transition::Applied(moved(
        CallState::Queued,
        CallState::Queued,
        None,
    )))
}

/// Whether a failure of `attempt` applies to the call: it is the current one of a call that has claimed nothing
/// and is not queued, whose wait if it waits has ended unless the failure is `INCOMPLETE`, whose retry if it backs
/// off is due, and Backend time is before the deadline.
fn unclaimed_attempt_is_failable(
    state: &FakeState,
    call_id: &CallId,
    attempt: AttemptNumber,
    outcome: &Outcome,
    now: Ts,
) -> bool {
    state.admitted.get(call_id).is_some_and(|stored| {
        matches!(
            stored.state,
            CallState::Admitted | CallState::Waiting | CallState::Backoff
        ) && stored.current_attempt == attempt
            && (outcome.code() == OutcomeCode::Incomplete
                || stored.wait_until.is_none_or(|until| until <= now))
            && now < stored.deadline
            && (stored.state != CallState::Backoff
                || state
                    .expiry
                    .get(&retry_due_key(*call_id))
                    .is_none_or(|(_, due)| *due <= now))
    })
}

fn retry_due_key(call_id: CallId) -> (ExpiryKind, ExpirySubject) {
    retry_due_key_of(call_id, &Branch::Unicast)
}

fn retry_due_key_of(call_id: CallId, branch: &Branch) -> (ExpiryKind, ExpirySubject) {
    (
        ExpiryKind::RetryDue,
        ExpirySubject::Branch {
            call_id,
            branch: branch.clone(),
        },
    )
}

fn branch_attempt_ref(call_id: CallId, group: &GroupName, attempt: AttemptNumber) -> AttemptRef {
    AttemptRef {
        call_id,
        branch: Branch::Group(group.clone()),
        attempt,
    }
}

/// The state a Broadcast shows while its branches wait or run, as the Backend derives it; `kept` while none of
/// them is queued or backing off.
fn derived_state(branches: &Branches, kept: CallState) -> CallState {
    let any = |wanted| branches.values().any(|branch| branch.state == wanted);
    if any(CallState::Running) {
        CallState::Running
    } else if any(CallState::Queued) {
        CallState::Queued
    } else if any(CallState::Backoff) {
        CallState::Backoff
    } else {
        kept
    }
}

/// The branch a resolve of a queue expiry or of a pre-claim failure names, in a call that is a Broadcast.
struct NamedBranch {
    call_id: CallId,
    group: GroupName,
    /// The attempt of a queued invocation that expired; `None` for a failure of a branch in backoff.
    queued_attempt: Option<AttemptNumber>,
    /// The attempt a failure before any claim names, which is the one the branch backs off for.
    failed_attempt: Option<AttemptNumber>,
    outcome: Outcome,
}

fn branch_ended_unclaimed(state: &FakeState, resolve: &Resolve) -> Option<NamedBranch> {
    let (call_id, group, queued_attempt, failed_attempt, outcome) =
        match (&resolve.reason, &resolve.target) {
            (
                ResolveReason::QueueExpired { outcome },
                ResolveTarget::Attempt(AttemptRef {
                    call_id,
                    branch: Branch::Group(group),
                    attempt,
                }),
            ) => (
                *call_id,
                group.clone(),
                Some(*attempt),
                None,
                outcome.clone(),
            ),
            (
                ResolveReason::Fail { outcome },
                ResolveTarget::Branch {
                    call_id,
                    branch: Branch::Group(group),
                    attempt,
                },
            ) => (
                *call_id,
                group.clone(),
                None,
                Some(*attempt),
                outcome.clone(),
            ),
            _ => return None,
        };
    state
        .admitted
        .get(&call_id)
        .is_some_and(|stored| !stored.branches.is_empty())
        .then_some(NamedBranch {
            call_id,
            group,
            queued_attempt,
            failed_attempt,
            outcome,
        })
}

/// `resolve` of the invocation of one branch that expired in its queue, or of one that failed before any
/// responder claimed it: that branch ends or backs off for a retry, and no other branch is touched.
fn resolve_branch(state: &mut FakeState, named: &NamedBranch, next: &Next, now: Ts) -> Transition {
    let Some(stored) = state
        .admitted
        .get_mut(&named.call_id)
        .filter(|stored| !stored.state.is_terminal() && now < stored.deadline)
    else {
        return Transition::Stale;
    };
    let call_id_text = stored.call.call_id.to_string();
    let Some(branch) = stored.branches.get_mut(&named.group) else {
        return Transition::Stale;
    };
    let applicable = branch.outcome.is_none()
        && match named.queued_attempt {
            Some(attempt) => branch.state == CallState::Queued && branch.current_attempt == attempt,
            None => {
                branch.state == CallState::Backoff
                    && Some(branch.current_attempt) == named.failed_attempt
            }
        };
    if !applicable {
        return Transition::Stale;
    }
    let ended = branch.current_attempt;
    let mut led_to = LedTo::Nothing;
    if let Next::RetryAt(retry_at) = next {
        back_off_branch(state, named.call_id, &named.group, *retry_at);
        led_to = retry_led_to(ended, named.outcome.clone(), *retry_at);
    } else {
        let outcome = Outcome {
            executed: Executed::No.into(),
            attempts: ended.get(),
            call_id: call_id_text,
            ..named.outcome.clone()
        };
        end_branch(state, named.call_id, &named.group, outcome);
    }
    state.expiry.remove(&(
        ExpiryKind::Queue,
        ExpirySubject::Attempt(branch_attempt_ref(named.call_id, &named.group, ended)),
    ));
    let stored = state
        .admitted
        .get_mut(&named.call_id)
        .expect("the call was just read");
    let left = stored.state;
    stored.state = derived_state(&stored.branches, left);
    let mut branch_moved = moved(left, stored.state, None);
    branch_moved.call.led_to = led_to;
    Transition::Applied(branch_moved)
}

/// `resolve` with `RetryAt` of a call that has claimed no attempt, or of its queued invocation that expired: the
/// call waits in `BACKOFF` for the retry.
fn resolve_retry(state: &mut FakeState, resolve: &Resolve, retry_at: Ts, now: Ts) -> Transition {
    let (call_id, applicable) = match (&resolve.reason, &resolve.target) {
        (ResolveReason::Fail { .. }, ResolveTarget::Unclaimed { call_id, .. }) => (*call_id, true),
        (ResolveReason::QueueExpired { .. }, ResolveTarget::Attempt(attempt)) => (
            attempt.call_id,
            state.admitted.get(&attempt.call_id).is_some_and(|stored| {
                stored.state == CallState::Queued
                    && stored.current_attempt == attempt.attempt
                    && now < stored.deadline
            }),
        ),
        _ => return Transition::Stale,
    };
    if !applicable {
        return Transition::Stale;
    }
    let (ResolveReason::Fail { outcome } | ResolveReason::QueueExpired { outcome }) =
        &resolve.reason
    else {
        return Transition::Stale;
    };
    Transition::Applied(back_off(state, call_id, retry_at, outcome.clone()))
}

/// The call's current attempt ended, and the call waits in `BACKOFF` until `retry_at` for the next one.
fn back_off(state: &mut FakeState, call_id: CallId, retry_at: Ts, retried_after: Outcome) -> Moved {
    let stored = state
        .admitted
        .get_mut(&call_id)
        .expect("a call that backs off was admitted");
    let left = stored.state;
    let ended = attempt_ref(call_id, stored.current_attempt);
    let next = AttemptNumber::try_from(stored.current_attempt.get() + 1)
        .expect("the number after an attempt is not zero");
    stored.retries += 1;
    stored.current_attempt = next;
    stored.state = CallState::Backoff;
    stored.queued_in = None;
    stored.wait_until = None;
    state
        .expiry
        .remove(&(ExpiryKind::Wait, ExpirySubject::Call(call_id)));
    state.expiry.remove(&(
        ExpiryKind::AttemptLease,
        ExpirySubject::Attempt(ended.clone()),
    ));
    state
        .expiry
        .remove(&(ExpiryKind::Queue, ExpirySubject::Attempt(ended)));
    state
        .expiry
        .remove(&(ExpiryKind::Dispatch, ExpirySubject::Call(call_id)));
    let id = ExpiryId::try_from(format!("{call_id}|")).expect("a call id is never empty");
    state.expiry.insert(retry_due_key(call_id), (id, retry_at));
    let mut backing_off = moved(left, CallState::Backoff, None);
    backing_off.call.led_to = LedTo::Retry {
        outcome: retried_after,
        attempt: next,
        at: retry_at,
    };
    backing_off
}

/// `cancel` of a unicast call selected by its call id.
fn cancel_call(
    state: &mut FakeState,
    call_id: CallId,
    reason: &CancelReason,
    by: String,
    now: Ts,
) -> CancelResult {
    let Some(stored) = state.admitted.get_mut(&call_id) else {
        return CancelResult::NotFound;
    };
    if let Some(outcome) = stored.outcome.clone() {
        let moved = replay(CallState::Completed, Some(outcome.clone()));
        return CancelResult::Finished {
            call_id,
            outcome,
            moved,
        };
    }
    if stored.state != CallState::Running && stored.live_attempt().is_none() {
        stored.cancel = Some(mark(reason, by, now));
        let attempt = attempt_ref(call_id, stored.current_attempt);
        let outcome = stored.decided(OutcomeCode::Cancelled);
        let left = stored.state;
        stored.complete(outcome.clone(), &Bytes::new(), now);
        forget_completed(state, call_id, attempt);
        return CancelResult::Finished {
            call_id,
            outcome: outcome.clone(),
            moved: moved(left, CallState::Completed, Some(outcome)),
        };
    }
    if stored.cancel.is_some() {
        return CancelResult::Stopping {
            call_id,
            moved: replay(CallState::Running, None),
        };
    }
    stored.cancel = Some(mark(reason, by, now));
    stored.offer_pending(OutcomeCode::Cancelled);
    let waiting = stored.state != CallState::Running;
    stored.state = CallState::Running;
    stored.queued_in = None;
    if waiting {
        state.expiry.remove(&retry_due_key(call_id));
    }
    stop_live_attempt(state, call_id, reason.as_str(), now);
    publish_call_changed(state, call_id, CallState::Running);
    CancelResult::Stopping {
        call_id,
        moved: moved(CallState::Running, CallState::Running, None),
    }
}

fn mark(reason: &CancelReason, by: String, now: Ts) -> CancelMark {
    CancelMark {
        requested_at: now,
        reason: reason.as_str().to_owned(),
        by,
    }
}

/// Drops every entry a call that completed held, and announces where it ended up.
fn forget_completed(state: &mut FakeState, call_id: CallId, attempt: AttemptRef) {
    forget_call_entries(state, call_id, attempt);
    publish_call_changed(state, call_id, CallState::Completed);
}

/// Marks the call's live attempt stopping for `reason` and sends it a cancel. An attempt that starts stopping
/// gets a `StopGrace` entry when its call was admitted with a stop grace; the value is the call's own, never
/// the configuration of the node that handles the stop.
fn stop_live_attempt(state: &mut FakeState, call_id: CallId, reason: &str, now: Ts) {
    let stopped = state
        .admitted
        .get_mut(&call_id)
        .map_or_else(Vec::new, |stored| stored.stopping(reason, now));
    for stopped in stopped {
        if let Some(due) = stopped.stop_grace_due {
            schedule_attempt_entry(
                &mut state.expiry,
                ExpiryKind::StopGrace,
                stopped.attempt.clone(),
                due,
            );
        }
        state.publish(
            Channel::Node(stopped.node_id),
            Event::CancelAttempt {
                attempt: stopped.attempt,
                reason: reason.to_owned(),
            },
        );
    }
}

/// An attempt a transition marked stopping: the cancel to send its node, and when its grace runs out if its
/// call bounds it.
struct StoppedAttempt {
    attempt: AttemptRef,
    node_id: NodeId,
    stop_grace_due: Option<Ts>,
}

/// The stop grace the admission copied onto the call record; `None` for the strict bound.
fn stop_grace_of(stored: &StoredCall) -> Option<Duration> {
    Some(stored.call.record.stop_grace_ms)
        .filter(|milliseconds| *milliseconds > 0)
        .map(Duration::from_millis)
}

/// The response a result carries, which a call that completed keeps for the parties waiting on it; a declared
/// error carries none.
fn response_of(result: &AttemptResult) -> Bytes {
    match result {
        AttemptResult::Ok { result } => result.clone(),
        AttemptResult::AppError { .. }
        | AttemptResult::Failed { .. }
        | AttemptResult::Cancelled => Bytes::new(),
    }
}

/// `source` as the outcome of one attempt: what the call knows about itself is not the attempt's.
fn as_attempt_outcome(source: &Outcome) -> Outcome {
    Outcome {
        executed: Executed::Unknown.into(),
        attempts: 0,
        call_id: String::new(),
        ..source.clone()
    }
}

/// Announces the state a transition left the call in on the call's own channel.
fn publish_call_changed(state: &mut FakeState, call_id: CallId, call_state: CallState) {
    state.publish(
        Channel::Call(call_id),
        Event::CallChanged {
            call_id,
            state: call_state,
        },
    );
}

fn attempt_ref(call_id: CallId, attempt: AttemptNumber) -> AttemptRef {
    AttemptRef {
        call_id,
        branch: Branch::Unicast,
        attempt,
    }
}

/// The subjects `claim` still holds: not acknowledged, moved or claimed again since it hid them.
fn held_by(state: &FakeState, kind: ExpiryKind, claim: &FakeExpiryClaim) -> Vec<ExpirySubject> {
    claim
        .subjects
        .iter()
        .filter(|subject| {
            let key = (kind, (*subject).clone());
            state
                .expiry
                .get(&key)
                .is_some_and(|(_, due_at)| *due_at == claim.hidden_until)
                && state
                    .holds
                    .get(&key)
                    .is_some_and(|(_, hold, _)| *hold == claim.hidden_until)
        })
        .cloned()
        .collect()
}

/// The ids and subjects of up to `batch` entries of `kind` due at `now`, earliest due first.
fn claim_due(
    state: &FakeState,
    kind: ExpiryKind,
    now: Ts,
    batch: u32,
) -> Vec<(ExpiryId, ExpirySubject)> {
    let mut due: Vec<(Ts, ExpiryId, ExpirySubject)> = state
        .expiry
        .iter()
        .filter(|((entry_kind, _), (_, due_at))| *entry_kind == kind && *due_at <= now)
        .map(|((_, subject), (id, due_at))| (*due_at, id.clone(), subject.clone()))
        .collect();
    due.sort_by(|left, right| (left.0, &left.1).cmp(&(right.0, &right.1)));
    due.truncate(usize::try_from(batch).unwrap_or(usize::MAX));
    due.into_iter()
        .map(|(_, id, subject)| (id, subject))
        .collect()
}

/// Whether this call of `method` is one a test made fail, counting it off.
fn failing(state: &mut FakeState, method: FailingMethod) -> bool {
    if let Some(passing) = state.passing.get_mut(&method)
        && *passing > 0
    {
        *passing -= 1;
        return false;
    }
    let Some(left) = state
        .failures
        .get(&method)
        .and_then(|calls| calls.checked_sub(1))
    else {
        return false;
    };
    state.failures.insert(method, left);
    true
}

/// One entry per group with live registrations serving `op`, by group name, as `members` returns it.
fn derived_members(state: &FakeState, op: &OpId, asker: &NodeId, now: Ts) -> Vec<GroupInfo> {
    let mut groups: BTreeMap<&GroupName, GroupInfo> = BTreeMap::new();
    for stored in state
        .registrations
        .values()
        .filter(|stored| stored.expires_at > now && stored.registration.ops.contains(op))
    {
        let group = &stored.registration.group;
        let info = groups.entry(group).or_insert_with(|| GroupInfo {
            group: group.clone(),
            live_registrations: 0,
            advertised_credits: 0,
            running_attempts: 0,
            local_registrations: 0,
            local_credits: 0,
        });
        info.live_registrations += 1;
        info.advertised_credits += u64::from(stored.advertised_credits);
        if stored.registration.node_id == *asker {
            info.local_registrations += 1;
            info.local_credits += u64::from(stored.advertised_credits);
        }
    }
    groups.into_values().collect()
}

/// Why a registration is not one a Backend stores.
fn invalid_registration(registration: &Registration) -> Option<String> {
    if registration.ops.is_empty() {
        return Some(format!("registration {} serves no op", registration.reg_id));
    }
    let mut seen = BTreeSet::new();
    registration
        .ops
        .iter()
        .find(|op| !seen.insert(*op))
        .map(|op| {
            format!(
                "registration {} lists op {op} more than once",
                registration.reg_id
            )
        })
}

/// What a claim read of the registration's queue: what it takes, and where it stopped if it stopped at the bound.
struct QueueScan {
    taken: Vec<(CallId, Branch)>,
    stopped_at: Option<CallId>,
    /// An invocation of the registration's group was kept from its Session alone.
    passed_over: bool,
}

/// The continuation of a claim of `reg_id` that stopped after the call `last`.
/// The id of a claim no test made, for a handler called on an entry nobody claimed.
pub(crate) fn unclaimed() -> ClaimId {
    ClaimId::try_from("claimed-by-no-reaper").expect("a claim id is not empty")
}

pub(crate) fn continuation_after(reg_id: &RegId, last: CallId) -> ClaimContinuation {
    ClaimContinuation::try_from(format!("{reg_id};{last}"))
        .expect("a continuation starts with a registration id")
}

/// The call a continuation handed out for `reg_id` says its claim stopped after.
fn continuation_position(continuation: &ClaimContinuation, reg_id: &RegId) -> Result<CallId> {
    continuation
        .as_str()
        .split_once(';')
        .filter(|(handed_out, _)| *handed_out == reg_id.to_string())
        .and_then(|(_, last)| last.parse().ok())
        .ok_or_else(|| BackendError::Invalid {
            detail: format!(
                "{continuation:?} is not a continuation handed out by a claim of registration {reg_id}"
            ),
        })
}

/// Reads the registration's queue, oldest call id first, after the call `after` if the claim goes on from a
/// continuation, as the adapters read a queue: it takes at most `max` of the invocations the registration may
/// claim, passes over the ones it may not (a queue expiry that has come) and stops at `CLAIM_PASS_BOUND` of them.
fn scan_queue(
    state: &FakeState,
    registration: &Registration,
    now: Ts,
    max: u32,
    after: Option<CallId>,
) -> QueueScan {
    let limit = usize::try_from(max).unwrap_or(usize::MAX);
    let bound = usize::try_from(CLAIM_PASS_BOUND).unwrap_or(usize::MAX);
    let mut scan = QueueScan {
        taken: Vec::new(),
        stopped_at: None,
        passed_over: false,
    };
    let mut passed = 0;
    let mut last = after;
    for (call_id, stored) in &state.admitted {
        if after.is_some_and(|at| *call_id <= at) || !registration.ops.contains(&stored.call.op) {
            continue;
        }
        let queued = stored
            .queued_in
            .as_ref()
            .filter(|(group, _)| stored.state == CallState::Queued && *group == registration.group)
            .map(|(_, expires_at)| (Branch::Unicast, *expires_at))
            .or_else(|| {
                stored
                    .branches
                    .get(&registration.group)
                    .filter(|branch| branch.state == CallState::Queued)
                    .and_then(|branch| branch.queued_until)
                    .map(|until| (Branch::Group(registration.group.clone()), until))
            });
        let Some((branch, expires_at)) = queued else {
            continue;
        };
        let avoided = expires_at > now
            && stored
                .queue_avoids
                .as_ref()
                .is_some_and(|(session, queued_at)| {
                    *session == registration.session_id
                        && ostrel_backend::types::expires_at(*queued_at, AVOIDING)
                            .is_ok_and(|until| now < until)
                });
        let deferred = expires_at > now
            && stored
                .queue_prefers
                .as_ref()
                .is_some_and(|(prefer, queued_at)| {
                    !prefer.prefers(&registration.labels)
                        && ostrel_backend::types::expires_at(*queued_at, prefer.wait)
                            .is_ok_and(|until| now < until)
                });
        if avoided || deferred {
            scan.passed_over = true;
            passed += 1;
        } else if expires_at > now {
            scan.taken.push((*call_id, branch));
            if scan.taken.len() == limit {
                break;
            }
        } else if passed == bound {
            scan.stopped_at = last;
            break;
        } else {
            passed += 1;
        }
        last = Some(*call_id);
    }
    scan
}

/// Starts the attempt of the call's queued invocation: the call becomes `RUNNING`, its `Queue` entry gives way
/// to the attempt's `AttemptLease` entry, and the invocation goes to the responder.
fn start_attempt(
    state: &mut FakeState,
    call_id: CallId,
    branch: &Branch,
    registration: &Registration,
    request: &ClaimRequest,
    (claimed_at, lease_expires_at): (Ts, Ts),
) -> Option<Invocation> {
    let stored = state.admitted.get_mut(&call_id)?;
    let (group, number) = match branch {
        Branch::Unicast => {
            let (group, _) = stored.queued_in.take()?;
            (group, stored.current_attempt)
        }
        Branch::Group(named) => {
            let queued = stored.branches.get_mut(named)?;
            queued.queued_until.take()?;
            (named.clone(), queued.current_attempt)
        }
    };
    let attempt = AttemptRef {
        call_id,
        branch: branch.clone(),
        attempt: number,
    };
    let span_id = stored.span_id_of(branch, number)?;
    let record = &stored.call.record;
    let attempt_timeout = record
        .policy
        .as_ref()
        .and_then(|policy| policy.attempt_timeout_ms)
        .map(Duration::from_millis);
    let invocation = Invocation {
        forwarded_token: None,
        attempt_ref: attempt.clone(),
        op: stored.call.op.clone(),
        revision: RevisionNumber::try_from(record.revision)
            .expect("an admitted call's record never names revision 0"),
        exchange_pattern: ExchangePattern::try_from(record.exchange_pattern)
            .expect("an admitted call's record always names an exchange pattern"),
        deadline: stored.deadline,
        idempotency_key: Some(record.idempotency_key.clone()).filter(|key| !key.is_empty()),
        payload: Bytes::from(record.request.clone()),
        metadata: Bytes::from(record.metadata.clone()),
        forward: Bytes::from(record.forward.clone()),
        trace: record.trace.clone().unwrap_or_default(),
        lease_expires_at,
        tenant: record.tenant.clone(),
        declared_errors: record
            .policy
            .as_ref()
            .map_or_default(|policy| policy.errors.clone()),
        progress_interval: progress_interval(record),
        attempt_deadline: attempt_timeout.and_then(|timeout| expires_at(claimed_at, timeout).ok()),
        attempt_span_id: span_id,
        encrypt_payloads: record
            .policy
            .as_ref()
            .is_some_and(|policy| policy.encrypt_payloads),
    };
    let made = StoredAttempt {
        record: AttemptRecord {
            redelivered: false,
            client_id: "client-a".to_owned(),
            attempt: attempt.attempt,
            group,
            reg_id: registration.reg_id,
            session_id: request.session_id.clone(),
            node_id: request.node_id,
            labels: registration.labels.clone(),
            claimed_at,
            lease_expires_at,
            stopping: None,
            outcome: None,
            ended_at: None,
            span_id,
        },
        accepted: None,
        reported_at: None,
    };
    match branch {
        Branch::Unicast => {
            stored.state = CallState::Running;
            stored.attempt = Some(made);
        }
        Branch::Group(named) => {
            if let Some(claimed) = stored.branches.get_mut(named) {
                claimed.state = CallState::Running;
                claimed.attempt = Some(made);
            }
            stored.state = derived_state(&stored.branches, stored.state);
        }
    }
    state
        .expiry
        .remove(&(ExpiryKind::Queue, ExpirySubject::Attempt(attempt.clone())));
    schedule_attempt_timers(
        &mut state.expiry,
        &attempt,
        &AttemptTimers {
            attempt_timeout,
            progress_interval: progress_interval(record),
            claimed_at,
            lease_expires_at,
        },
    );
    Some(invocation)
}

/// What a claimed attempt is watched for.
#[derive(Clone, Copy)]
struct AttemptTimers {
    attempt_timeout: Option<Duration>,
    progress_interval: Option<Duration>,
    claimed_at: Ts,
    lease_expires_at: Ts,
}

/// Gives a claimed attempt the entries that stop it when it outlives its timeout or reports no progress, and the
/// one that ends it when its lease runs out.
fn schedule_attempt_timers(
    expiry: &mut HashMap<(ExpiryKind, ExpirySubject), (ExpiryId, Ts)>,
    attempt: &AttemptRef,
    timers: &AttemptTimers,
) {
    let after_claim =
        |wait: Option<Duration>| wait.and_then(|wait| due_after(timers.claimed_at, wait));
    if let Some(due) = after_claim(timers.attempt_timeout) {
        schedule_attempt_entry(expiry, ExpiryKind::AttemptTimeout, attempt.clone(), due);
    }
    if let Some(due) = after_claim(timers.progress_interval) {
        schedule_attempt_entry(expiry, ExpiryKind::Progress, attempt.clone(), due);
    }
    schedule_attempt_entry(
        expiry,
        ExpiryKind::AttemptLease,
        attempt.clone(),
        timers.lease_expires_at,
    );
}

/// Renews one heartbeat entry's attempt lease, re-homing the attempt to the reporting Session and node.
fn renew_attempt(
    state: &mut FakeState,
    entry: &AttemptProgress,
    lease_expires_at: Ts,
    now: Ts,
) -> AttemptState {
    let attempt_ref = &entry.attempt_ref;
    let interval = state
        .admitted
        .get(&attempt_ref.call_id)
        .and_then(|stored| progress_interval(&stored.call.record));
    let fresh = entry.progress.as_ref().filter(|sent| {
        let recorded = state
            .admitted
            .get(&attempt_ref.call_id)
            .and_then(|stored| stored.progress_id_of(&attempt_ref.branch));
        recorded != Some((attempt_ref.attempt, sent.id))
    });
    let live = state
        .admitted
        .get_mut(&attempt_ref.call_id)
        .and_then(|stored| match &attempt_ref.branch {
            Branch::Unicast => stored.attempt.as_mut(),
            Branch::Group(group) => stored
                .branches
                .get_mut(group)
                .and_then(|branch| branch.attempt.as_mut()),
        })
        .filter(|attempt| attempt.record.attempt == attempt_ref.attempt)
        .filter(|attempt| attempt.record.ended_at.is_none())
        .filter(|attempt| attempt.record.lease_expires_at > now);
    let Some(attempt) = live else {
        return AttemptState::Gone;
    };
    attempt.record.session_id = entry.session_id.clone();
    attempt.record.node_id = entry.node_id;
    attempt.record.lease_expires_at = lease_expires_at;
    let state_of_attempt = match &attempt.record.stopping {
        Some(stopping) => AttemptState::CancelRequested {
            reason: stopping.reason.clone(),
        },
        None => AttemptState::Running,
    };
    let rearmed = fresh
        .filter(|_report| attempt.record.stopping.is_none())
        .and_then(|_report| {
            attempt.reported_at = Some(now);
            due_after(now, interval?)
        });
    if let Some(report) = fresh
        && let Some(stored) = state.admitted.get_mut(&attempt_ref.call_id)
    {
        stored.progress = Some(Progress {
            at: Some(now.into()),
            ..report.progress.clone()
        });
        stored.record_progress_id(&attempt_ref.branch, (attempt_ref.attempt, report.id));
    }
    schedule_attempt_entry(
        &mut state.expiry,
        ExpiryKind::AttemptLease,
        attempt_ref.clone(),
        lease_expires_at,
    );
    if let Some(due) = rearmed {
        schedule_attempt_entry(
            &mut state.expiry,
            ExpiryKind::Progress,
            attempt_ref.clone(),
            due,
        );
    }
    state_of_attempt
}

fn progress_interval(record: &CallRecordInit) -> Option<Duration> {
    record
        .policy
        .as_ref()
        .and_then(|policy| policy.progress_interval_ms)
        .map(Duration::from_millis)
}

/// What a responder's result makes of its attempt, and whether it wins the call whatever else is pending.
struct ReportedOutcome {
    outcome: Outcome,
    wins: bool,
}

/// What a responder's result makes of its attempt, with the `executed` the outcome catalogue gives it. An `OK`
/// and a non-retryable declared error win the call even while another outcome is pending.
fn outcome_of_result(result: &AttemptResult, stopping: bool) -> ReportedOutcome {
    let of_attempt = |code: OutcomeCode, executed: Executed| Outcome {
        code: code.into(),
        executed: executed.into(),
        ..Outcome::default()
    };
    let (outcome, wins) = match result {
        AttemptResult::Ok { .. } => (of_attempt(OutcomeCode::Ok, Executed::Yes), true),
        AttemptResult::AppError { err, retryable } => {
            let executed = if *retryable {
                Executed::No
            } else {
                Executed::Yes
            };
            (
                Outcome {
                    app_error: err.app_error(*retryable).ok(),
                    ..of_attempt(OutcomeCode::AppError, executed)
                },
                !*retryable,
            )
        }
        AttemptResult::Failed {
            detail,
            detail_code,
        } => (
            Outcome {
                detail: detail.clone(),
                detail_code: detail_code.clone(),
                ..of_attempt(OutcomeCode::ResponderFailed, Executed::Unknown)
            },
            false,
        ),
        AttemptResult::Cancelled if stopping => {
            (of_attempt(OutcomeCode::Cancelled, Executed::Unknown), false)
        }
        AttemptResult::Cancelled => (
            Outcome {
                detail_code: "UNREQUESTED_CANCEL".to_owned(),
                ..of_attempt(OutcomeCode::ResponderFailed, Executed::Unknown)
            },
            false,
        ),
    };
    ReportedOutcome { outcome, wins }
}

/// Drops every expiry entry of a call that has become terminal.
fn forget_call_entries(state: &mut FakeState, call_id: CallId, attempt: AttemptRef) {
    for entry in [
        (ExpiryKind::Dispatch, ExpirySubject::Call(call_id)),
        (ExpiryKind::CallDeadline, ExpirySubject::Call(call_id)),
        (ExpiryKind::StreamIdle, ExpirySubject::Call(call_id)),
        (ExpiryKind::Queue, ExpirySubject::Attempt(attempt.clone())),
        (
            ExpiryKind::AttemptLease,
            ExpirySubject::Attempt(attempt.clone()),
        ),
        (
            ExpiryKind::AttemptTimeout,
            ExpirySubject::Attempt(attempt.clone()),
        ),
        (ExpiryKind::StopGrace, ExpirySubject::Attempt(attempt)),
        retry_due_key(call_id),
    ] {
        state.expiry.remove(&entry);
    }
    settle_dedup_record(state, call_id);
}

/// What the end of a call does to the Dedup Record it owns: an outcome the record keeps completes it, any
/// other releases the key. The fake keeps no window of its own, so a completed record expires at completion.
fn settle_dedup_record(state: &mut FakeState, call_id: CallId) {
    let Some(stored) = state.admitted.get(&call_id) else {
        return;
    };
    let (Some(spec), Some(outcome), Some(completed_at)) = (
        stored.call.dedup.as_ref(),
        stored.outcome.as_ref(),
        stored.completed_at,
    ) else {
        return;
    };
    let key = (stored.call.op.clone(), spec.scope_hash, spec.key_hash);
    let size = stored.result.as_ref().map_or(0, |result| {
        u64::try_from(result.payload.len()).unwrap_or(u64::MAX)
    });
    let terms = DedupTerms {
        window: Duration::ZERO,
        max_cached_result_bytes: u64::MAX,
    };
    let effect = RecordEffect::of(outcome, size, &terms);
    let owned = state
        .claims
        .get(&key)
        .is_some_and(|record| record.call_id == call_id);
    if !owned {
        return;
    }
    match effect {
        RecordEffect::Release => {
            state.claims.remove(&key);
        }
        RecordEffect::Complete { cached } => {
            if let Some(record) = state.claims.get_mut(&key) {
                record.state = DedupRecordState::Completed { cached };
                record.expires_at = Some(completed_at.max(record.admitted_at));
            }
        }
    }
}

/// Deletes up to `limit` terminal calls whose retention has passed, with everything they kept.
fn sweep_calls(state: &mut FakeState, now: Ts, limit: usize) -> usize {
    let swept: Vec<CallId> = expired_calls(state, now).take(limit).collect();
    for call_id in &swept {
        state.admitted.remove(call_id);
    }
    swept.len()
}

/// Deletes the results of up to `limit` terminal calls whose retention has passed, keeping their records.
fn sweep_results(state: &mut FakeState, now: Ts, limit: usize) -> usize {
    let swept: Vec<CallId> = expired_calls(state, now)
        .filter(|call_id| {
            state
                .admitted
                .get(call_id)
                .is_some_and(|stored| stored.result.is_some())
        })
        .take(limit)
        .collect();
    for call_id in swept.iter().copied() {
        state
            .admitted
            .entry(call_id)
            .and_modify(|stored| stored.result = None);
    }
    swept.len()
}

/// The terminal calls whose retention has passed, by call id.
fn expired_calls(state: &FakeState, now: Ts) -> impl Iterator<Item = CallId> + '_ {
    state
        .admitted
        .iter()
        .filter(move |(_, stored)| {
            stored
                .expires_at()
                .is_some_and(|expires_at| expires_at <= now)
        })
        .map(|(call_id, _)| *call_id)
}

/// Deletes up to `limit` registrations whose lease has run out. Their groups lost them when the leases ended,
/// which nobody was told; the sweep that deletes them announces the change.
fn sweep_registrations(state: &mut FakeState, now: Ts, limit: usize) -> usize {
    let swept: Vec<(RegId, Vec<OpId>)> = state
        .registrations
        .iter()
        .filter(|(_, stored)| stored.expires_at <= now)
        .map(|(reg_id, stored)| (*reg_id, stored.registration.ops.clone()))
        .take(limit)
        .collect();
    for (reg_id, ops) in &swept {
        state.registrations.remove(reg_id);
        for op in ops {
            state.publish(
                Channel::Membership,
                Event::MembershipChanged { op: op.clone() },
            );
        }
    }
    swept.len()
}

/// Deletes up to `limit` nodes whose lease has run out.
fn sweep_nodes(state: &mut FakeState, now: Ts, limit: usize) -> usize {
    let swept: Vec<NodeId> = state
        .nodes
        .iter()
        .filter(|(_, stored)| stored.expires_at <= now)
        .map(|(node_id, _)| *node_id)
        .take(limit)
        .collect();
    for node_id in &swept {
        state.nodes.remove(node_id);
    }
    swept.len()
}

/// The `NodeLease` entry of a node, identified as the in-memory Backend identifies it.
fn schedule_node_entry(
    expiry: &mut HashMap<(ExpiryKind, ExpirySubject), (ExpiryId, Ts)>,
    node_id: NodeId,
    due_at: Ts,
) {
    let id = ExpiryId::try_from(node_id.to_string()).expect("a node id is never empty");
    expiry.insert(
        (ExpiryKind::NodeLease, ExpirySubject::Node(node_id)),
        (id, due_at),
    );
}

/// The entry of `kind` about a call, identified as the in-memory Backend identifies it.
fn schedule_call_entry(
    expiry: &mut HashMap<(ExpiryKind, ExpirySubject), (ExpiryId, Ts)>,
    kind: ExpiryKind,
    call_id: CallId,
    due_at: Ts,
) {
    let id = ExpiryId::try_from(call_id.to_string()).expect("a call id is never empty");
    expiry.insert((kind, ExpirySubject::Call(call_id)), (id, due_at));
}

/// The entry of `kind` about an attempt, identified as the in-memory Backend identifies it.
fn schedule_attempt_entry(
    expiry: &mut HashMap<(ExpiryKind, ExpirySubject), (ExpiryId, Ts)>,
    kind: ExpiryKind,
    attempt: AttemptRef,
    due_at: Ts,
) {
    let id = ExpiryId::try_from(format!(
        "{}/{}/{}",
        attempt.call_id, attempt.branch, attempt.attempt
    ))
    .expect("an attempt entry id starts with a call id");
    expiry.insert((kind, ExpirySubject::Attempt(attempt)), (id, due_at));
}

/// When something due `after` the instant expires.
fn due_at(from: Ts, after: Duration) -> Ts {
    due_after(from, after).expect("a test entry is due inside the backend time range")
}

/// When a timer started at `from` comes due; `None` when Backend time does not reach that far.
fn due_after(from: Ts, after: Duration) -> Option<Ts> {
    i64::try_from(after.as_micros())
        .ok()
        .and_then(|micros| from.unix_micros().checked_add(micros))
        .and_then(|micros| Ts::try_from(micros).ok())
}

/// The checks of F115 that a call without dedup or quotas can fail.
fn invalid_new_call(call: &NewCall) -> Option<String> {
    let record = &call.record;
    let policy = record.policy.as_ref();
    let problem = if record.call_id != call.call_id.to_string() {
        "the record names another call"
    } else if record.op_id != call.op.to_string() {
        "the record names another op"
    } else if record.revision == 0 {
        "the record has revision 0"
    } else if record.exchange_pattern == 0 {
        "the record has no exchange pattern"
    } else if policy.is_none() {
        "the record has no policy snapshot"
    } else if policy.is_some_and(|policy| policy.dispatch == 0) {
        "the policy snapshot has no dispatch"
    } else if policy.is_some_and(|policy| policy.attempt_timeout_ms == Some(0)) {
        "the policy snapshot has a zero attempt timeout"
    } else if policy.is_some_and(|policy| policy.progress_interval_ms == Some(0)) {
        "the policy snapshot has a zero progress interval"
    } else if call.dispatch_grace.is_zero()
        || !call.dispatch_grace.subsec_nanos().is_multiple_of(1_000)
    {
        "the dispatch grace is not a positive number of microseconds"
    } else {
        return None;
    };
    Some(problem.to_owned())
}

fn scripted<T>(kind: fn(Box<FakeFailure>) -> BackendError) -> Result<T> {
    Err(kind(Box::new(FakeFailure::Scripted)))
}

#[async_trait::async_trait]
impl Backend for FakeBackend {
    fn capabilities(&self) -> &Capabilities {
        if self.notifying.load(std::sync::atomic::Ordering::SeqCst) {
            &NOTIFYING_CAPABILITIES
        } else {
            &CAPABILITIES
        }
    }

    async fn now(&self) -> Result<Ts> {
        self.record(FakeCall::Now);
        if failing(&mut self.state(), FailingMethod::Now) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        Ok(self.clock.now())
    }

    async fn layout_version(&self) -> Result<Option<u32>> {
        self.refused("layout_version")
    }

    async fn migrate(&self, _to: u32) -> Result<()> {
        self.refused("migrate")
    }

    async fn put_revision(&self, _w: RevisionWrite, _expect_seq: Seq) -> Result<PutRevision> {
        self.refused("put_revision")
    }

    async fn delete_contract(
        &self,
        _package: &ContractPackage,
        _expect_seq: Seq,
        _ops: &BTreeSet<OpId>,
    ) -> Result<ContractDeletion> {
        self.refused("delete_contract")
    }

    async fn contracts(&self, since: Seq) -> Result<ContractChanges> {
        self.record(FakeCall::Contracts { since });
        let state = self.state();
        let changes = state
            .contracts
            .values()
            .filter(|(changed_at, _)| *changed_at > since)
            .filter_map(|(_, revisions)| revisions.last().cloned())
            .map(ContractChange::Latest)
            .collect();
        Ok(ContractChanges {
            seq: state.seq,
            changes,
        })
    }

    async fn revision(
        &self,
        package: &ContractPackage,
        rev: RevisionNumber,
    ) -> Result<Option<Revision>> {
        self.record(FakeCall::Revision {
            package: package.clone(),
            rev,
        });
        if failing(&mut self.state(), FailingMethod::Revision) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        Ok(self
            .state()
            .contracts
            .get(package)
            .and_then(|(_, revisions)| {
                revisions
                    .iter()
                    .find(|revision| revision.meta.revision == rev)
                    .cloned()
            }))
    }

    async fn revisions(&self, package: &ContractPackage) -> Result<Vec<RevisionMeta>> {
        if failing(&mut self.state(), FailingMethod::Revisions) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        Ok(self
            .state()
            .contracts
            .get(package)
            .map_or_else(Vec::new, |(_, revisions)| {
                revisions
                    .iter()
                    .map(|revision| revision.meta.clone())
                    .collect()
            }))
    }

    async fn node_heartbeat(&self, node: &NodeInfo, ttl: Duration) -> Result<()> {
        self.record(FakeCall::NodeHeartbeat {
            node: node.clone(),
            ttl,
        });
        self.apply_node_heartbeat(node, ttl)
    }

    async fn node_leave(&self, node_id: &NodeId) -> Result<()> {
        self.record(FakeCall::NodeLeave { node_id: *node_id });
        self.apply_node_leave(*node_id);
        Ok(())
    }

    async fn nodes(&self) -> Result<Vec<NodeInfo>> {
        self.record(FakeCall::Nodes);
        let now = self.clock.now();
        let mut state = self.state();
        if failing(&mut state, FailingMethod::Nodes) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        Ok(state
            .nodes
            .values()
            .filter(|stored| stored.expires_at > now)
            .map(|stored| stored.info.clone())
            .collect())
    }

    async fn acquire_sampler(&self, node: &NodeId, ttl: Duration) -> Result<SamplerLease> {
        self.record(FakeCall::AcquireSampler { node: *node, ttl });
        let hold = self.state().sampler_holds.pop_front();
        if let Some(gate) = hold {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        let now = self.clock.now();
        let mut state = self.state();
        if failing(&mut state, FailingMethod::AcquireSampler) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        let lease_ends = expires_at(now, ttl).map_err(|error| BackendError::Invalid {
            detail: error.to_string(),
        })?;
        match state.sampler {
            Some((holder, ends)) if ends > now && holder != *node => {
                Ok(SamplerLease::HeldBy(holder))
            }
            _ => {
                state.sampler = Some((*node, lease_ends));
                Ok(SamplerLease::Held)
            }
        }
    }

    async fn release_sampler(&self, node: &NodeId) -> Result<()> {
        self.record(FakeCall::ReleaseSampler { node: *node });
        let mut state = self.state();
        if failing(&mut state, FailingMethod::ReleaseSampler) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        if state.sampler.is_some_and(|(holder, _)| holder == *node) {
            state.sampler = None;
        }
        Ok(())
    }

    async fn cluster_counts(&self) -> Result<ClusterCounts> {
        self.record(FakeCall::ClusterCounts);
        let hold = self.state().counts_holds.pop_front();
        if let Some(gate) = hold {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        let mut state = self.state();
        if failing(&mut state, FailingMethod::ClusterCounts) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        Ok(state.cluster_counts.clone())
    }

    async fn register(&self, r: Registration) -> Result<RegId> {
        self.record(FakeCall::Register(r.clone()));
        self.apply_register(r)
    }

    async fn renew(&self, session: &SessionId, regs: &[RegRenewal]) -> Result<Vec<LeaseState>> {
        self.record(FakeCall::Renew {
            session: session.clone(),
            regs: regs.to_vec(),
        });
        self.apply_renew(session, regs)
    }

    async fn deregister(&self, reg_id: &RegId) -> Result<Deregistration> {
        self.record(FakeCall::Deregister { reg_id: *reg_id });
        let mut state = self.state();
        if failing(&mut state, FailingMethod::Deregister) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        if state.removed_by_another_operator.remove(reg_id) {
            state.registrations.remove(reg_id);
        }
        Ok(if state.registrations.remove(reg_id).is_some() {
            Deregistration::Removed
        } else {
            Deregistration::Absent
        })
    }

    async fn members(&self, op: &OpId, asker: &NodeId) -> Result<Vec<GroupInfo>> {
        self.record(FakeCall::Members {
            op: op.clone(),
            asker: *asker,
        });
        self.apply_members(op, asker)
    }

    async fn registrations(&self, f: RegFilter, page: Page) -> Result<Paged<RegistrationInfo>> {
        if failing(&mut self.state(), FailingMethod::Registrations) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        let now = self.clock.now();
        let after = page.after.as_ref().map(|cursor| cursor.as_str().to_owned());
        let state = self.state();
        let mut items: Vec<RegistrationInfo> = state
            .registrations
            .values()
            .filter(|stored| stored.expires_at > now)
            .filter(|stored| {
                f.op.as_ref()
                    .is_none_or(|op| stored.registration.ops.contains(op))
                    && f.group
                        .as_ref()
                        .is_none_or(|group| stored.registration.group == *group)
                    && f.node
                        .as_ref()
                        .is_none_or(|node| stored.registration.node_id == *node)
            })
            .filter(|stored| {
                after
                    .as_ref()
                    .is_none_or(|after| stored.registration.reg_id.to_string() > *after)
            })
            .map(|stored| RegistrationInfo {
                registration: stored.registration.clone(),
                advertised_credits: stored.advertised_credits,
                expires_at: stored.expires_at,
            })
            .collect();
        items.sort_by_key(|info| info.registration.reg_id.to_string());
        let limit = usize::try_from(page.limit.get()).unwrap_or(usize::MAX);
        let next = (items.len() > limit)
            .then(|| items.get(limit - 1))
            .flatten()
            .and_then(|last| Cursor::try_from(last.registration.reg_id.to_string()).ok());
        items.truncate(limit);
        Ok(Paged { items, next })
    }

    async fn admit(&self, c: NewCall) -> Result<Admission> {
        self.record(FakeCall::Admit(c.clone()));
        let mut reply = self.state().admit_replies.pop_front();
        loop {
            match reply {
                None | Some(AdmitReply::Apply) => return self.apply_admit(c),
                Some(AdmitReply::NotExecuted) => {
                    return scripted(|source| BackendError::NotExecuted { source });
                }
                Some(AdmitReply::ContractDeleted) => {
                    return Err(OpClosureRefusal::Deleted { op: c.op.clone() }.into_error());
                }
                Some(AdmitReply::ClosedByDeletion) => {
                    return Err(OpClosureRefusal::Closed { op: c.op.clone() }.into_error());
                }
                Some(AdmitReply::Ambiguous { executed }) => {
                    if executed {
                        self.apply_admit(c)?;
                    }
                    return scripted(|source| BackendError::Ambiguous { source });
                }
                Some(AdmitReply::Invalid { detail }) => {
                    return Err(BackendError::Invalid { detail });
                }
                Some(AdmitReply::NoAnswer) => return future::pending().await,
                Some(AdmitReply::Answer(admission)) => return Ok(admission),
                Some(AdmitReply::After { delay, then }) => {
                    tokio::time::sleep(delay).await;
                    reply = Some(*then);
                }
                Some(AdmitReply::Held { gate, then }) => {
                    gate.entered.notify_one();
                    gate.release.notified().await;
                    reply = Some(*then);
                }
            }
        }
    }

    async fn wait(&self, entries: &[WaitEntry]) -> Result<Vec<WaitAnswer>> {
        self.state().wait_batches.push(entries.len());
        for entry in entries {
            self.record(FakeCall::Wait {
                call_id: entry.call,
                until: entry.until,
                recheck_at: entry.recheck_at,
            });
        }
        let hold = self.state().wait_holds.pop_front();
        if let Some(gate) = hold {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        entries.iter().map(|entry| self.wait_entry(entry)).collect()
    }

    async fn dispatch(&self, call: &CallId, d: DispatchSpec) -> Result<Transition> {
        self.record(FakeCall::Dispatch {
            call_id: *call,
            spec: d.clone(),
        });
        self.apply_dispatch(*call, &d)
    }

    async fn dispatch_and_claim(
        &self,
        call: &CallId,
        d: DispatchSpec,
        claim: LocalClaim,
    ) -> Result<DispatchedClaim> {
        self.record(FakeCall::DispatchAndClaim {
            call_id: *call,
            spec: d.clone(),
            claim: claim.clone(),
        });
        let hold = self.state().dispatch_claim_holds.pop_front();
        if let Some(gate) = hold {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        self.apply_dispatch_and_claim(*call, &d, &claim)
    }

    async fn claim_invocations(&self, c: ClaimRequest) -> Result<Claimed> {
        self.record(FakeCall::ClaimInvocations(c.clone()));
        let hold = self.state().claim_holds.pop_front().flatten();
        if let Some(gate) = hold {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        self.apply_claim(&c)
    }

    async fn complete(&self, a: &AttemptRef, r: AttemptResult, next: Next) -> Result<Completion> {
        self.record(FakeCall::Complete {
            attempt: a.clone(),
            result: r.clone(),
            next: next.clone(),
        });
        self.apply_complete(a, r, &next)
    }

    async fn resolve(&self, r: Resolve) -> Result<Transition> {
        self.record(FakeCall::Resolve(r.clone()));
        self.apply_resolve(&r)
    }

    async fn progress(&self, p: &[AttemptProgress]) -> Result<Vec<AttemptState>> {
        self.record(FakeCall::Progress(p.to_vec()));
        self.apply_progress(p)
    }

    async fn cancel(&self, s: CallSelector, c: CancelRequest) -> Result<CancelResult> {
        self.record(FakeCall::Cancel {
            selector: s.clone(),
            request: c.clone(),
        });
        let call_id = match s {
            CallSelector::CallId(call_id) => call_id,
            CallSelector::IdempotencyKey { op, scope, key } => {
                let held = self
                    .state()
                    .claims
                    .get(&(op, dedup_hash(&scope), dedup_hash(&key)))
                    .map(|record| record.call_id);
                let Some(held) = held else {
                    return Ok(CancelResult::NotFound);
                };
                held
            }
        };
        let reason = CancelReason::try_from(c.reason).map_err(|error| BackendError::Invalid {
            detail: error.to_string(),
        })?;
        let now = self.clock.now();
        let mut state = self.state();
        if failing(&mut state, FailingMethod::Cancel) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        Ok(cancel_call(&mut state, call_id, &reason, c.by, now))
    }

    async fn call(&self, id: &CallId) -> Result<Option<CallRecord>> {
        self.record(FakeCall::Call { call_id: *id });
        self.read_record(id, FailingMethod::Call).await
    }

    async fn call_status(&self, id: &CallId) -> Result<Option<CallStatus>> {
        self.record(FakeCall::CallStatus { call_id: *id });
        Ok(self
            .read_record(id, FailingMethod::CallStatus)
            .await?
            .map(|record| CallStatus::of_record(&record)))
    }

    /// A display listing that skipped a shard and shows nothing of the calls it holds: a reader that takes it for
    /// the listing it must act on misses every call the fake holds.
    async fn calls_shown(&self, _f: CallFilter, _page: Page) -> Result<CallsShown> {
        Ok(CallsShown::Partial {
            shown: Paged {
                items: Vec::new(),
                next: None,
            },
            unanswered: vec![ShardIndex::new(1)],
        })
    }

    async fn calls(&self, f: CallFilter, page: Page) -> Result<Paged<CallSummary>> {
        self.record(FakeCall::Calls(f.clone()));
        let gate = self
            .calls_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(gate) = gate {
            let mut receiver = gate.subscribe();
            if receiver.wait_for(|released| *released).await.is_err() {
                return scripted(|source| BackendError::NotExecuted { source });
            }
        }
        if failing(&mut self.state(), FailingMethod::Calls) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        let after = page.after.as_ref().map(|cursor| cursor.as_str().to_owned());
        let state = self.state();
        let mut items: Vec<CallSummary> = state
            .admitted
            .iter()
            .filter(|(_, stored)| {
                f.state.is_none_or(|wanted| wanted.matches(stored.state))
                    && f.op
                        .as_ref()
                        .is_none_or(|op| stored.call.record.op_id == op.to_string())
                    && f.client_id
                        .as_ref()
                        .is_none_or(|client_id| stored.call.record.client_id == *client_id)
                    && f.tenant
                        .as_ref()
                        .is_none_or(|tenant| stored.call.record.tenant == *tenant)
            })
            .filter_map(|(call_id, stored)| {
                Some(CallSummary {
                    call_id: *call_id,
                    op: stored.call.record.op_id.parse().ok()?,
                    state: stored.state,
                    tenant: stored.call.record.tenant.clone(),
                    scope: stored.call.record.scope.clone(),
                    client_id: stored.call.record.client_id.clone(),
                    admitted_at: stored.admitted_at,
                    deadline: stored.deadline,
                    outcome: stored.outcome.clone(),
                })
            })
            .filter(|summary| {
                after
                    .as_ref()
                    .is_none_or(|after| summary.call_id.to_string() > *after)
            })
            .collect();
        items.sort_by_key(|summary| summary.call_id.to_string());
        let limit = usize::try_from(page.limit.get()).unwrap_or(usize::MAX);
        let next = (items.len() > limit)
            .then(|| items.get(limit - 1))
            .flatten()
            .and_then(|last| Cursor::try_from(last.call_id.to_string()).ok());
        items.truncate(limit);
        Ok(Paged { items, next })
    }

    async fn result(&self, id: &CallId) -> Result<Option<StoredResult>> {
        self.record(FakeCall::Result { call_id: *id });
        if failing(&mut self.state(), FailingMethod::Result) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        Ok(self
            .state()
            .admitted
            .get(id)
            .and_then(|stored| stored.result.clone()))
    }

    async fn branch_results(
        &self,
        id: &CallId,
        excluded: &BTreeSet<String>,
    ) -> Result<Option<Vec<BranchResult>>> {
        self.record(FakeCall::BranchResults {
            call_id: *id,
            excluded: excluded.clone(),
        });
        if failing(&mut self.state(), FailingMethod::BranchResults) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        let read = self.state().admitted.get(id).map(|stored| {
            if let Some(decided) = &stored.decided {
                return decided
                    .branches
                    .iter()
                    .filter(|result| !excluded.contains(&result.group))
                    .cloned()
                    .collect();
            }
            stored
                .branches
                .iter()
                .filter(|(_, branch)| branch.state == CallState::Completed)
                .filter(|(group, _)| !excluded.contains(&group.to_string()))
                .map(|(group, branch)| BranchResult {
                    group: group.to_string(),
                    outcome: branch.outcome.clone(),
                    payload: branch.response.to_vec(),
                })
                .collect()
        });
        let hold = self.state().branch_holds.pop_front();
        if let Some(gate) = hold {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        Ok(read)
    }

    async fn dedup_record(&self, op: &OpId, scope: &str, key: &str) -> Result<Option<DedupRecord>> {
        self.record(FakeCall::DedupRecord {
            op: op.clone(),
            scope: scope.to_owned(),
            key: key.to_owned(),
        });
        if failing(&mut self.state(), FailingMethod::DedupRecord) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        Ok(self
            .state()
            .claims
            .get(&(op.clone(), dedup_hash(scope), dedup_hash(key)))
            .cloned())
    }

    async fn grant(&self, s: &StreamRef, granted_seq: u64, granted_bytes: u64) -> Result<()> {
        self.record(FakeCall::Grant {
            stream: s.clone(),
            granted_seq,
            granted_bytes,
        });
        if failing(&mut self.state(), FailingMethod::Grant) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        streams::grant(&mut self.state(), s, granted_seq, granted_bytes)
    }

    async fn stream_state(&self, s: &StreamRef) -> Result<StreamState> {
        self.record(FakeCall::StreamState { stream: s.clone() });
        if failing(&mut self.state(), FailingMethod::StreamState) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        streams::stream_state(&self.state(), s)
    }

    async fn append(&self, s: &StreamRef, item: StreamItem) -> Result<AppendResult> {
        self.record(FakeCall::Append {
            stream: s.clone(),
            item: item.clone(),
        });
        if failing(&mut self.state(), FailingMethod::Append) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        let now = self.clock.now();
        streams::append(&mut self.state(), s, item, now)
    }

    async fn read(&self, s: &StreamRef, from_seq: u64, max: u32) -> Result<Vec<StreamItem>> {
        self.record(FakeCall::Read {
            stream: s.clone(),
            from_seq,
            max,
        });
        if failing(&mut self.state(), FailingMethod::Read) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        streams::read(&mut self.state(), s, from_seq, max)
    }

    async fn streaming_calls_of(&self, node_id: &NodeId) -> Result<Vec<CallId>> {
        self.record(FakeCall::StreamingCallsOf { node_id: *node_id });
        if failing(&mut self.state(), FailingMethod::StreamingCallsOf) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        Ok(streams::streaming_calls_of(
            &self.state(),
            &node_id.to_string(),
        ))
    }

    async fn claim_expired(
        &self,
        claim_id: ClaimId,
        kind: ExpiryKind,
        batch: u32,
        claim_ttl: Duration,
    ) -> Result<Vec<Expired>> {
        self.record(FakeCall::ClaimExpired {
            claim_id: claim_id.clone(),
            kind,
            batch,
            claim_ttl,
        });
        self.apply_claim_expired(claim_id, kind, batch, claim_ttl)
    }

    async fn release_expired(&self, kind: ExpiryKind, claim_id: &ClaimId) -> Result<()> {
        self.record(FakeCall::ReleaseExpired {
            kind,
            claim_id: claim_id.clone(),
        });
        let now = self.clock.now();
        let mut state = self.state();
        if failing(&mut state, FailingMethod::ReleaseExpired) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        let Some(claim) = state.expiry_claims.remove(&(kind, claim_id.clone())) else {
            return Ok(());
        };
        if claim.hidden_until <= now {
            return Ok(());
        }
        for subject in held_by(&state, kind, &claim) {
            if let Some((_, due_at)) = state.expiry.get_mut(&(kind, subject)) {
                *due_at = now;
            }
        }
        Ok(())
    }

    async fn ack_expired(
        &self,
        kind: ExpiryKind,
        claim_id: &ClaimId,
        ids: &[ExpiryId],
    ) -> Result<()> {
        self.record(FakeCall::AckExpired {
            kind,
            ids: ids.to_vec(),
        });
        let mut state = self.state();
        if failing(&mut state, FailingMethod::AckExpired) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        let FakeState { expiry, holds, .. } = &mut *state;
        expiry.retain(|key @ (entry_kind, _), (id, due_at)| {
            let still_held = holds
                .get(key)
                .is_some_and(|(_, hold, holder)| hold == due_at && holder == claim_id);
            *entry_kind != kind || !ids.contains(id) || !still_held
        });
        Ok(())
    }

    async fn sweep(&self, kind: SweepKind, batch: u32) -> Result<u64> {
        self.record(FakeCall::Sweep { kind, batch });
        self.apply_sweep(kind, batch)
    }

    async fn subscribe(&self, channels: &[Channel]) -> Result<EventStream> {
        self.record(FakeCall::Subscribe(channels.to_vec()));
        let hold = self.state().subscribe_holds.pop_front();
        if let Some(gate) = hold {
            gate.entered.notify_one();
            gate.release.notified().await;
        }
        let mut state = self.state();
        if failing(&mut state, FailingMethod::Subscribe) {
            return scripted(|source| BackendError::NotExecuted { source });
        }
        if channels.is_empty() {
            return Err(BackendError::Invalid {
                detail: "a subscription needs at least one channel".to_owned(),
            });
        }
        let inbox = Arc::new(Mutex::new(SubscriberInbox::default()));
        state.subscriptions.push(Subscription {
            channels: channels.to_vec(),
            inbox: Arc::downgrade(&inbox),
        });
        Ok(Box::pin(Inbox(inbox)))
    }

    async fn unsubscribe(&self, channels: &[Channel]) -> Result<()> {
        self.record(FakeCall::Unsubscribe(channels.to_vec()));
        if channels.is_empty() {
            return Err(BackendError::Invalid {
                detail: "an unsubscribe needs at least one channel".to_owned(),
            });
        }
        for subscription in &mut self.state().subscriptions {
            subscription
                .channels
                .retain(|channel| !channels.contains(channel));
        }
        Ok(())
    }

    async fn notify(&self, channel: Channel, event: Event) -> Result<()> {
        self.record(FakeCall::Notify {
            channel: channel.clone(),
            event: event.clone(),
        });
        if !channel.carries(&event) {
            return Err(BackendError::Invalid {
                detail: format!("channel {channel} does not carry {event:?}"),
            });
        }
        self.state().publish(channel, event);
        Ok(())
    }

    async fn put_dek(&self, _dek: WrappedDek) -> Result<()> {
        self.refused("put_dek")
    }

    async fn dek(&self, _id: &DekId) -> Result<Option<WrappedDek>> {
        self.refused("dek")
    }

    async fn append_audit(&self, e: AuditEvent) -> Result<()> {
        let bound = i64::try_from(ostrel_backend::types::AUDIT_FUTURE_BOUND.as_micros())
            .unwrap_or(i64::MAX);
        let refusal = if e.id.is_empty() {
            Some("an audit event needs an id")
        } else if e.action.is_empty() {
            Some("an audit event needs an action")
        } else if e.at_unix_us < 0 {
            Some("an audit event is dated before the Unix epoch")
        } else if e.at_unix_us > self.clock.now().unix_micros().saturating_add(bound) {
            Some("an audit event is dated beyond the bound past the Backend's time")
        } else {
            None
        };
        if let Some(detail) = refusal {
            return Err(BackendError::Invalid {
                detail: detail.to_owned(),
            });
        }
        self.state().audit.push(e);
        Ok(())
    }

    async fn audit(&self, _f: AuditFilter, _page: Page) -> Result<Paged<AuditEvent>> {
        self.refused("audit")
    }
}

/// What the fake reports a transition made: the call's states and outcome, and no attempts, which the core does
/// not read. The fake keeps no record of whose call it is, so it names the one op every call of it has.
fn moved(left: CallState, entered: CallState, outcome: Option<Outcome>) -> Moved {
    Moved {
        made: Made::New,
        call: CallMove {
            sampled: false,
            trace_id: None,
            led_to: LedTo::Nothing,
            op: "acme.fake.v1.Fake/Do"
                .parse()
                .expect("the fake's op is an op id"),
            exchange_pattern: ExchangePattern::RequestResponse,
            admitted_at: Ts::UNIX_EPOCH,
            left,
            entered,
            outcome,
        },
        attempts: Vec::new(),
    }
}

/// What the fake reports for a transition it found made already.
fn replay(state: CallState, outcome: Option<Outcome>) -> Moved {
    Moved {
        made: Made::Replay,
        ..moved(state, state, outcome)
    }
}

fn replayed(completion: &Completion) -> Completion {
    match completion {
        Completion::Accepted { is_final, moved } => Completion::Accepted {
            is_final: *is_final,
            moved: Moved {
                made: Made::Replay,
                ..moved.clone()
            },
        },
        Completion::AlreadyCompleted | Completion::Gone => completion.clone(),
    }
}
