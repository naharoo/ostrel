use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::time::Duration;

use bytes::Bytes;
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, GroupName, OpId, RegId,
};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AppError, BranchResult, ExchangePattern, Outcome, Progress, TraceContext,
};
use ostrel_proto::ostrel::internal::v1::CallRecordInit;
use ostrel_values::{NodeId, Ts};
use prost::Message as _;

use super::admission::{Ttl, TtlError};
use super::contracts::RevisionNumber;
use super::forwarded_token::ForwardedToken;
use super::moved::{Made, Moved};
use super::opaque_id::{ClaimContinuation, ClaimId, SessionId};
use super::report_id::ReportId;
use super::span_id::SpanId;

/// Everything `admit` needs to create a call atomically.
#[derive(Debug, Clone, PartialEq)]
pub struct NewCall {
    pub call_id: CallId,
    pub op: OpId,
    pub record: CallRecordInit,
    /// The raw user token of a call whose op forwards it. The Backend keeps it in a field of the call record of
    /// its own, never inside `record`, hands it to every claimed invocation and deletes it when the call becomes
    /// terminal. It is not part of what makes two sends the same admission: a send of a call that ended does not
    /// bring it back.
    pub forwarded_token: Option<ForwardedToken>,
    /// How long after its admission the call's deadline falls. The Backend stamps the admission time and the
    /// deadline from the clock of the step that admits the call, and answers both, so that every later time the
    /// call is given is counted from a time its own shard returned.
    pub timeout: Duration,
    /// How long after admission the call's `Dispatch` watchdog is due (`housekeeping.dispatch_grace`).
    pub dispatch_grace: Duration,
    /// Absent when the op is not idempotent or the call carries no idempotency key.
    pub dedup: Option<DedupSpec>,
    /// The EXACT-mode quotas that apply to the call.
    pub quotas: Vec<QuotaCheck>,
    /// The id of the call's span, drawn by the node. A call that is admitted again, or joined by a duplicate,
    /// keeps the id stored first.
    pub span_id: SpanId,
}

impl NewCall {
    /// Whether `other` is a send of the same admission: everything but the span id, which a send again may draw
    /// anew and a Backend ignores because the first send's id stands.
    pub fn is_the_same_call_as(&self, other: &Self) -> bool {
        let Self {
            call_id,
            op,
            record,
            forwarded_token: _,
            timeout,
            dispatch_grace,
            dedup,
            quotas,
            span_id: _,
        } = self;
        *call_id == other.call_id
            && *op == other.op
            && *record == other.record
            && *timeout == other.timeout
            && *dispatch_grace == other.dispatch_grace
            && *dedup == other.dedup
            && *quotas == other.quotas
    }
}

/// SHA-256 hashes identifying a call's Dedup Record and the request it was admitted with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DedupSpec {
    pub scope_hash: [u8; 32],
    pub key_hash: [u8; 32],
    pub request_hash: [u8; 32],
}

/// `key_hash` is `sha256(quota_name || 0x00 || key)`.
#[derive(Debug, Clone, PartialEq)]
pub enum QuotaCheck {
    Rate {
        name: String,
        key_hash: [u8; 32],
        rate_per_second: f64,
        burst: u32,
    },
    /// The slot is held until the call is terminal.
    Concurrency {
        name: String,
        key_hash: [u8; 32],
        max_in_flight: u32,
    },
}

/// The result of `admit`. A replay with the same `call_id` returns the original `Admitted`, `Attached` or
/// `Conflict` with `made` set to [`Made::Replay`], an `Admitted` with the times its first send was stamped with;
/// `Throttled` changed nothing and is evaluated afresh.
///
/// Every variant is a way an admission ends, so a node counts each admit it makes once by its variant and, for
/// the ones with `made`, only while `made` is [`Made::New`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    Admitted {
        call_id: CallId,
        made: Made,
        /// The time of the admission, read from the clock of the shard that holds the call.
        admitted_at: Ts,
        /// `admitted_at` plus the call's timeout.
        deadline: Ts,
    },
    /// A Dedup Record with an equal request hash exists: the caller becomes an attachment of its call.
    Attached {
        call_id: CallId,
        record_state: DedupRecordState,
        made: Made,
    },
    /// A Dedup Record with a different request hash exists.
    Conflict {
        call_id: CallId,
        made: Made,
    },
    Throttled {
        quota: String,
        retry_after: Duration,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DedupRecordState {
    InFlight,
    Completed { cached: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DedupRecord {
    pub call_id: CallId,
    pub request_hash: [u8; 32],
    pub state: DedupRecordState,
    pub admitted_at: Ts,
    /// Set once completed; an in-flight record does not expire by time.
    pub expires_at: Option<Ts>,
}

/// The result of a precondition-checked transition (`wait`, `dispatch`, `resolve`).
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "an answer is returned once and matched at once, so boxing the move would only add an allocation per transition"
)]
pub enum Transition {
    Applied(Moved),
    /// The call, branch or attempt has moved on; nothing changed. A transition sent again after its answer was
    /// lost finds its precondition gone and is stale too: only the answer to the first send says what it made.
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchSpec {
    /// Where the invocation is queued, and the id of the span of the attempt it creates.
    pub target: Target,
    /// From `BACKOFF` this must equal the branch's `current_attempt`; otherwise it becomes it.
    pub attempt: AttemptNumber,
    pub queue_expires_at: Ts,
    /// The Session of the previous attempt, which may not claim the invocation while it is younger than 1 s.
    pub avoid_session: Option<SessionId>,
    /// Stored on the call by a Broadcast's first dispatch.
    pub collect: Option<CollectRule>,
    /// The instance labels the invocation prefers its claimer to carry, none for no preference. A Broadcast
    /// dispatches to every group and takes none: a dispatch of one with a preference is Invalid.
    pub prefer: Option<InstancePreference>,
}

/// A preference for the registrations that carry certain labels, as plain data the claim matches: a claim by a
/// registration that lacks any of `labels` (a label it does not have, or has with another value) passes the
/// invocation over while it is younger than `wait` in Backend time, and takes it afterwards like any other claim.
/// A registration that carries every label claims the invocation at once. The Backend never interprets how the
/// labels came to be wanted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstancePreference {
    pub labels: BTreeMap<String, String>,
    pub wait: Duration,
}

impl InstancePreference {
    /// Whether a registration with `labels` is one this preference prefers: it carries every label with its value.
    /// A preference of no labels prefers every registration.
    /// Whether the wait is one the Backend can count: above zero, whole microseconds and within the time range.
    /// Every adapter refuses a dispatch whose preference is not.
    pub fn check_wait(&self) -> Result<(), TtlError> {
        Ttl::within_range(self.wait, MAX_BACKEND_TIME_MICROS.unsigned_abs().into()).map(drop)
    }

    pub fn prefers(&self, labels: &BTreeMap<String, String>) -> bool {
        self.labels
            .iter()
            .all(|(name, value)| labels.get(name) == Some(value))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// The queue of one group. `branch` is [`Branch::Unicast`] for a unicast call, else the branch being retried.
    ///
    /// `span_id` is the id the node drew for the attempt this dispatch creates: the invocation carries it, the
    /// claim copies it into the attempt's record, and an attempt that ends unclaimed is read with it.
    Group {
        branch: Branch,
        group: GroupName,
        span_id: SpanId,
    },
    /// The op's unassigned queue. With `allowed_groups`, only registrations of those groups may claim it.
    Unassigned {
        allowed_groups: Option<Vec<GroupName>>,
        span_id: SpanId,
    },
    /// One branch per group of the Membership snapshot, each with the id of its first attempt's span.
    Broadcast { branches: Vec<BranchTarget> },
}

/// A group a Broadcast dispatches a branch to, with the id of the span of the branch's first attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchTarget {
    pub group: GroupName,
    pub span_id: SpanId,
}

/// The Collect Policy of a Broadcast, applied by the Backend as a counting rule over its branches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectRule {
    All,
    FirstOk,
    Quorum(NonZeroU32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimRequest {
    pub claim_id: ClaimId,
    pub reg_id: RegId,
    pub session_id: SessionId,
    pub node_id: NodeId,
    pub max: u32,
    pub lease_ttl: Duration,
    /// Where the claim before it, which stopped at the bound, left each queue; none for a claim that starts at
    /// the head of every queue.
    pub continuation: Option<ClaimContinuation>,
}

impl ClaimRequest {
    /// Whether `other` is a send of the same claim.
    pub fn is_the_same_claim_as(&self, other: &Self) -> bool {
        let Self {
            claim_id,
            reg_id,
            session_id,
            node_id,
            max,
            lease_ttl,
            continuation,
        } = self;
        *claim_id == other.claim_id
            && *reg_id == other.reg_id
            && *session_id == other.session_id
            && *node_id == other.node_id
            && *max == other.max
            && *lease_ttl == other.lease_ttl
            && *continuation == other.continuation
    }
}

/// What a claim answered: the invocations it started, and where each queue was left if it stopped at the bound on
/// the entries it may pass over in a queue, so that more may be claimable.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Claimed {
    pub invocations: Vec<Invocation>,
    /// Present exactly when the claim stopped at the bound: the next claim of the registration that carries it
    /// goes on from there.
    pub continuation: Option<ClaimContinuation>,
    /// Whether the claim passed over a queued invocation that its registration may not take but another
    /// registration of its group may: one that avoids its Session. An empty queue, an entry whose queue expiry
    /// has come and an entry only another group may claim are not passed over in this sense.
    pub passed_over: bool,
}

impl Claimed {
    /// A claim that read every queue it needed to and passed over nothing.
    pub fn complete(invocations: Vec<Invocation>) -> Self {
        Self {
            invocations,
            continuation: None,
            passed_over: false,
        }
    }

    pub fn stopped_at_bound(&self) -> bool {
        self.continuation.is_some()
    }
}

/// One claimed delivery of an attempt to a responder. The `payload`, `metadata` (an encoded `CallMetadata`) and
/// `forward` (an encoded `ForwardBlob`) are user data, enveloped when payload encryption applies.
#[derive(Debug, Clone, PartialEq)]
pub struct Invocation {
    pub attempt_ref: AttemptRef,
    pub op: OpId,
    pub revision: RevisionNumber,
    pub exchange_pattern: ExchangePattern,
    pub deadline: Ts,
    pub idempotency_key: Option<String>,
    pub payload: Bytes,
    pub metadata: Bytes,
    pub forward: Bytes,
    /// The user token of a call whose op forwards it, while the call has not ended.
    pub forwarded_token: Option<ForwardedToken>,
    pub trace: TraceContext,
    pub lease_expires_at: Ts,
    pub tenant: String,
    /// The error types the op declares, in the order its policy lists them.
    pub declared_errors: Vec<String>,
    /// How soon after its claim or its last report an attempt must report progress; absent without a progress
    /// requirement.
    pub progress_interval: Option<Duration>,
    /// When the attempt times out: its own claim plus the attempt timeout, so a redelivery counts from its claim;
    /// absent without an attempt timeout.
    pub attempt_deadline: Option<Ts>,
    /// The id of the attempt's span, the one its dispatch carried.
    pub attempt_span_id: SpanId,
    /// Whether the call's policy encrypts its payloads: what says that `payload`, `forward` and
    /// `forwarded_token` are envelopes, which the token is whatever the policy says once a provider is
    /// configured.
    pub encrypt_payloads: bool,
}

/// What a responder reported for an attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttemptResult {
    Ok {
        result: Bytes,
    },
    AppError {
        err: AppErrorBlob,
        retryable: bool,
    },
    Failed {
        detail: String,
        detail_code: String,
    },
    /// The responder acknowledged a cancel.
    Cancelled,
}

impl AttemptResult {
    /// The bytes the result counts against a Dedup Record's cache limit: an `OK`'s response, a declared error's
    /// blob, and nothing for the rest, which are never cached.
    pub fn size(&self) -> u64 {
        let bytes = match self {
            Self::Ok { result } => result.len(),
            Self::AppError { err, .. } => err.0.len(),
            Self::Failed { .. } | Self::Cancelled => 0,
        };
        u64::try_from(bytes).unwrap_or(u64::MAX)
    }
}

/// An encoded `AppError`. Payload encryption envelopes only its `payload`; its `type`, `retryable` and `message`
/// stay readable, so the Backend returns them in `Outcome.app_error`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppErrorBlob(pub Bytes);

/// Why an [`AppErrorBlob`] is not the declared error of a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AppErrorBlobError {
    #[error("an app error blob is not an encoded AppError")]
    Undecodable,
    #[error("an app error blob names no error type")]
    NoType,
    #[error("an app error blob says retryable is {blob} but its result says {result}")]
    RetryableMismatch { blob: bool, result: bool },
}

impl AppErrorBlob {
    /// The declared error, with its payload as stored, of a result whose `retryable` flag is `retryable`.
    pub fn app_error(&self, retryable: bool) -> Result<AppError, AppErrorBlobError> {
        let app_error = AppError::decode(self.0.clone())
            .map_err(|_undecodable| AppErrorBlobError::Undecodable)?;
        if app_error.r#type.is_empty() {
            return Err(AppErrorBlobError::NoType);
        }
        if app_error.retryable != retryable {
            return Err(AppErrorBlobError::RetryableMismatch {
                blob: app_error.retryable,
                result: retryable,
            });
        }
        Ok(app_error)
    }
}

/// The continuation the core decided for an attempt-level outcome; the Backend applies it only while its
/// preconditions on the attempt still hold.
#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    /// Final for the branch, unless another attempt is still live: then it becomes the pending outcome.
    Final,
    /// `current_attempt += 1`, `retries += 1`, `BACKOFF`, `RetryDue` at the time.
    RetryAt(Ts),
    /// `current_attempt += 1`, enqueued now in the same group; `redeliveries += 1`, `retries` unchanged.
    /// `span_id` is the id of the span of the attempt the redelivery creates.
    Redeliver {
        queue_expires_at: Ts,
        span_id: SpanId,
    },
    /// The attempt stays live but stopping; the branch gets the pending outcome.
    Stop { pending_outcome: Outcome },
    /// The attempt stays live but stopping and becomes non-current: `current_attempt += 1`, `retries += 1`,
    /// `BACKOFF`, `RetryDue` at the time.
    StopAndRetryAt(Ts),
}

/// The latest time, in microseconds since the Unix epoch, a continuation may name: 2^53, which every adapter holds
/// exactly.
pub const MAX_BACKEND_TIME_MICROS: i64 = 1 << 53;

/// A time past [`MAX_BACKEND_TIME_MICROS`], which an adapter that holds times as doubles cannot keep exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the time {at} is beyond the backend time range")]
pub struct BeyondTimeRange {
    pub at: Ts,
}

/// Checks `at` against the range of [`MAX_BACKEND_TIME_MICROS`]: the one rule a deadline, a queue expiry, the end
/// of a wait and the time of a continuation share.
pub fn check_time_range(at: Ts) -> Result<(), BeyondTimeRange> {
    if at.unix_micros() > MAX_BACKEND_TIME_MICROS {
        return Err(BeyondTimeRange { at });
    }
    Ok(())
}

/// Why a continuation cannot be applied whatever its call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NextError {
    #[error("the time {at} of a continuation is beyond the backend time range")]
    BeyondTimeRange { at: Ts },
}

impl Next {
    /// The time the continuation waits for, if it names one: the retry time or the queue expiry.
    pub fn time(&self) -> Option<Ts> {
        match self {
            Self::RetryAt(at) | Self::StopAndRetryAt(at) => Some(*at),
            Self::Redeliver {
                queue_expires_at, ..
            } => Some(*queue_expires_at),
            Self::Final | Self::Stop { .. } => None,
        }
    }

    /// Checks the time of the continuation against the range of [`MAX_BACKEND_TIME_MICROS`].
    pub fn check_range(&self) -> Result<(), NextError> {
        match self.time().map(check_time_range) {
            Some(Err(BeyondTimeRange { at })) => Err(NextError::BeyondTimeRange { at }),
            Some(Ok(())) | None => Ok(()),
        }
    }

    /// Whether the attempt ends now, rather than staying live as a stopping attempt.
    pub fn ends_attempt(&self) -> bool {
        match self {
            Self::Final | Self::RetryAt(_) | Self::Redeliver { .. } => true,
            Self::Stop { .. } | Self::StopAndRetryAt(_) => false,
        }
    }

    /// Whether the branch's `current_attempt` moves to the next attempt number.
    pub fn advances_current_attempt(&self) -> bool {
        match self {
            Self::RetryAt(_) | Self::Redeliver { .. } | Self::StopAndRetryAt(_) => true,
            Self::Final | Self::Stop { .. } => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "an answer is returned once and matched at once, so boxing the move would only add an allocation per result"
)]
pub enum Completion {
    /// The result was recorded; `is_final` when it made the call or branch final. An exact replay returns the
    /// original completion with `moved.made` set to [`Made::Replay`].
    Accepted { is_final: bool, moved: Moved },
    /// Another result is already final.
    AlreadyCompleted,
    /// The attempt or its call no longer exists.
    Gone,
}

/// A node- or reaper-produced outcome with the continuation the core decided for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolve {
    pub reason: ResolveReason,
    pub target: ResolveTarget,
    pub next: Next,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ResolveReason {
    AttemptLost,
    AttemptTimedOut,
    ProgressMissed,
    /// An invocation nobody claimed before its queue expiry; `outcome` is `OVERLOADED` or `NO_RESPONDERS`, as the
    /// core decided from the queue's live registrations.
    QueueExpired {
        outcome: Outcome,
    },
    /// An invocation of a unicast call that no registration of the group whose queue held it claimed before its
    /// queue expiry, moved to the queue of another group of the same op. No attempt ends: the invocation keeps
    /// its attempt, its span and the call's deadline, the group it leaves is added to the branch's
    /// `passed_over`, and `queue_expires_at` is the new queue expiry. It carries `Next::Final`, since nothing
    /// follows an attempt that has not ended.
    QueueReselected {
        group: GroupName,
        queue_expires_at: Ts,
    },
    WaitExpired,
    Deadline,
    StopGraceExpired,
    CollectSatisfied,
    /// Ends the streaming call `STREAM_INTERRUPTED`: a call with no live attempt completes, a running one keeps
    /// the outcome pending while its attempts stop for `STREAM_INTERRUPTED`. Targets a call, takes `Next::Final`,
    /// and is `Stale` for a call that ended or is ending. `detail_code` is the outcome's detail code when the
    /// core says why the stream was interrupted (`SEQ_GAP`); a code that is empty is `Invalid`.
    StreamInterrupted {
        detail_code: Option<String>,
    },
    /// Ends the streaming call `DEADLINE_EXCEEDED` with detail code `IDLE_TIMEOUT` as `StreamInterrupted` does,
    /// stopping its attempts for `IDLE_TIMEOUT`; `Stale` unless the call's `StreamIdle` entry is due or held by a
    /// claim, so an item that moved it after a reaper claimed it keeps the call going.
    StreamIdle,
    /// Ends the streaming call with the outcome the core decided for an item that broke the stream's policy
    /// (`REJECTED` or `RESPONDER_FAILED`, with its reject reason and detail codes), as `StreamInterrupted` does,
    /// stopping its attempts for the name of the outcome's code. Targets a call, takes `Next::Final`, and is
    /// `Stale` for a call that ended or is ending; `Invalid` for a call that does not stream and for any other
    /// outcome code.
    StreamViolated {
        outcome: Outcome,
    },
    Fail {
        outcome: Outcome,
    },
}

/// What a resolution applies to; the Backend checks it against the stored identity and returns `Stale` when it
/// no longer matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveTarget {
    Attempt(AttemptRef),
    /// The attempt of a branch of a Broadcast that no responder has claimed, as the failing party read it to be
    /// the branch's current one.
    Branch {
        call_id: CallId,
        branch: Branch,
        attempt: AttemptNumber,
    },
    Call(CallId),
    /// The attempt of a call that no responder has claimed, as the failing party read it to be the call's
    /// current one.
    Unclaimed {
        call_id: CallId,
        attempt: AttemptNumber,
    },
}

/// A heartbeat entry for one in-flight attempt, re-homing it to the reporting Session and node.
#[derive(Debug, Clone, PartialEq)]
pub struct AttemptProgress {
    pub attempt_ref: AttemptRef,
    pub session_id: SessionId,
    pub node_id: NodeId,
    pub lease_ttl: Duration,
    /// Present only for a progress report from the handler; automatic heartbeats carry none.
    pub progress: Option<ReportedProgress>,
}

/// A progress report a heartbeat carries, with the id the node drew for it when it received it from the responder.
///
/// The Backend records the report with its own time in `at`, whatever time `progress` carries. An entry whose id
/// is the one recorded last for its attempt is that report sent again.
#[derive(Debug, Clone, PartialEq)]
pub struct ReportedProgress {
    pub id: ReportId,
    pub progress: Progress,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttemptState {
    /// Live and not stopping, current or not.
    Running,
    /// Live and stopping, for whatever reason.
    CancelRequested { reason: String },
    /// Ended.
    Gone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallSelector {
    CallId(CallId),
    /// The scope is computed from the requesting caller's identity.
    IdempotencyKey {
        op: OpId,
        scope: String,
        key: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancelRequest {
    /// At most 256 characters.
    pub reason: String,
    /// The principal that requested the cancel.
    pub by: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CancelResult {
    /// The cancel flag is set and the live attempts are stopping; the call completes when they end.
    Stopping {
        call_id: CallId,
        moved: Moved,
    },
    /// The call is finished, by this cancel or before it: terminal, or a Broadcast with a decided outcome.
    /// `moved.made` says which.
    Finished {
        call_id: CallId,
        outcome: Outcome,
        moved: Moved,
    },
    NotFound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CallState {
    Admitted,
    Waiting,
    Queued,
    Running,
    Backoff,
    Completed,
}

impl CallState {
    /// Whether the call has its final outcome; every other state can still change.
    pub fn is_terminal(self) -> bool {
        match self {
            Self::Completed => true,
            Self::Admitted | Self::Waiting | Self::Queued | Self::Running | Self::Backoff => false,
        }
    }
}

/// A call as stored in the Backend. A unicast call has exactly one branch, [`Branch::Unicast`].
#[derive(Debug, Clone, PartialEq)]
pub struct CallRecord {
    pub init: CallRecordInit,
    /// The user token the call was admitted with, present until the call is terminal.
    pub forwarded_token: Option<ForwardedToken>,
    pub dedup: Option<DedupRef>,
    pub admitted_at: Ts,
    pub deadline: Ts,
    pub wait_until: Option<Ts>,
    pub state: CallState,
    pub cancel: Option<CancelMark>,
    pub collect: Option<CollectRule>,
    pub branches: Vec<BranchRecord>,
    /// Broadcast only: the call-level outcome fixed by the Collect Policy, with the branch results so far.
    pub decided_outcome: Option<DecidedOutcome>,
    pub progress: Option<Progress>,
    /// Set once the call is terminal.
    pub outcome: Option<Outcome>,
    pub expires_at: Option<Ts>,
    /// The id of the call's span, the one its admission carried.
    pub span_id: SpanId,
}

/// The `op` is the call's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DedupRef {
    pub scope_hash: [u8; 32],
    pub key_hash: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancelMark {
    pub requested_at: Ts,
    pub reason: String,
    pub by: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BranchRecord {
    pub branch: Branch,
    pub state: CallState,
    pub current_attempt: AttemptNumber,
    pub retries: u32,
    pub redeliveries: u32,
    pub pending_outcome: Option<Outcome>,
    pub outcome: Option<Outcome>,
    pub attempts: Vec<AttemptRecord>,
    /// The group whose queue holds the branch's invocation while it waits to be claimed. `None` once it is
    /// claimed or its queue expiry has ended it, and for an invocation in the op's unassigned queue.
    pub queued_group: Option<GroupName>,
    /// The groups whose queues held the branch's current invocation until their queue expiry came, and which
    /// moved it to another group, in the order it left them. Empty for an invocation that was never moved, and
    /// for each new attempt.
    pub passed_over: Vec<GroupName>,
    /// The id of the span of every attempt a dispatch or a redelivery created for the branch, claimed or not, in
    /// the order of the attempts.
    pub dispatched: Vec<DispatchedAttempt>,
    /// Every retry the branch scheduled, in the order they were scheduled.
    pub scheduled_retries: Vec<ScheduledRetry>,
}

/// A retry a transition scheduled: the attempt it will make, the Backend time of the transition that scheduled it
/// and the time it is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScheduledRetry {
    pub attempt: AttemptNumber,
    pub scheduled_at: Ts,
    pub due_at: Ts,
}

impl BranchRecord {
    /// The id of the span of attempt `attempt`: the one its dispatch carried, which an attempt that ended
    /// unclaimed has only here.
    pub fn span_id_of(&self, attempt: AttemptNumber) -> Option<SpanId> {
        self.dispatched
            .iter()
            .find(|dispatched| dispatched.attempt == attempt)
            .map(|dispatched| dispatched.span_id)
    }
}

/// An attempt a dispatch or a redelivery created, with the id of its span, when its invocation was queued and,
/// for an attempt that left the queue unclaimed, how it ended.
#[derive(Debug, Clone, PartialEq)]
pub struct DispatchedAttempt {
    pub attempt: AttemptNumber,
    pub span_id: SpanId,
    /// The Backend time of the dispatch or redelivery that queued the invocation. A move to another group's
    /// queue keeps it.
    pub queued_at: Ts,
    /// How the attempt ended when its invocation left the queue with nobody having claimed it: a queue expiry
    /// that retried or ended the call, or the end of the call itself. `None` while it is queued and for an attempt
    /// that was claimed, which its [`AttemptRecord`] dates.
    pub unclaimed_end: Option<UnclaimedEnd>,
}

/// When an attempt that was never claimed ended, and with what outcome.
#[derive(Debug, Clone, PartialEq)]
pub struct UnclaimedEnd {
    pub at: Ts,
    pub outcome: Outcome,
    /// The group whose queue held the invocation, which is the group the attempt was for; `None` for an
    /// invocation in the op's unassigned queue, which is for no group.
    pub group: Option<GroupName>,
}

/// A claimed attempt.
#[derive(Debug, Clone, PartialEq)]
pub struct AttemptRecord {
    pub attempt: AttemptNumber,
    pub group: GroupName,
    pub reg_id: RegId,
    /// The client that owned the registration when the attempt was claimed; only a registration of that client
    /// holds the attempt.
    pub client_id: String,
    pub session_id: SessionId,
    pub node_id: NodeId,
    /// The responder instance's labels.
    pub labels: BTreeMap<String, String>,
    pub claimed_at: Ts,
    pub lease_expires_at: Ts,
    pub stopping: Option<StoppingMark>,
    /// Set once the attempt ended, together with `ended_at`.
    pub outcome: Option<Outcome>,
    pub ended_at: Option<Ts>,
    /// The id of the attempt's span, the one its dispatch carried.
    pub span_id: SpanId,
    /// Whether the end of the attempt led to the redelivery of its invocation, which the call span of the attempt's
    /// end dates by `ended_at`.
    pub redelivered: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoppingMark {
    pub reason: String,
    pub since: Ts,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DecidedOutcome {
    pub outcome: Outcome,
    pub branches: Vec<BranchResult>,
}

/// What a party waiting on a call reads of its record, and nothing else: no request, no forwarded metadata, no
/// attempt. It is the projection [`CallStatus::of_record`] makes of the record, and what `call_status` returns.
#[derive(Debug, Clone, PartialEq)]
pub struct CallStatus {
    pub op_id: String,
    pub tenant: String,
    /// The facts of the policy snapshot a waiting party needs; none for a record that has no snapshot.
    pub policy: Option<StatusPolicy>,
    pub state: CallState,
    pub deadline: Ts,
    pub cancel_requested: bool,
    pub progress: Option<Progress>,
    pub outcome: Option<Outcome>,
    /// What the call's unicast branch holds; none when the call has no unicast branch, as a Broadcast has not
    /// once it is dispatched.
    pub unicast: Option<UnicastStatus>,
    pub decided_outcome: Option<DecidedOutcome>,
    /// The attempts the call has made, summed over its branches: the number of the last attempt a dispatch or a
    /// redelivery created, so a retry that is scheduled and not dispatched yet is not one.
    pub attempts: u32,
}

/// The facts of a policy snapshot a [`CallStatus`] carries, as stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusPolicy {
    pub dispatch: i32,
    pub timeout_ms: u64,
    pub encrypt_payloads: bool,
}

/// What a call's unicast branch holds that a status shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UnicastStatus {
    pub pending_outcome: Option<Outcome>,
}

impl CallStatus {
    /// The status of the call `record` describes.
    pub fn of_record(record: &CallRecord) -> Self {
        Self {
            op_id: record.init.op_id.clone(),
            tenant: record.init.tenant.clone(),
            policy: record.init.policy.as_ref().map(|policy| StatusPolicy {
                dispatch: policy.dispatch,
                timeout_ms: policy.timeout_ms,
                encrypt_payloads: policy.encrypt_payloads,
            }),
            state: record.state,
            deadline: record.deadline,
            cancel_requested: record.cancel.is_some(),
            progress: record.progress.clone(),
            outcome: record.outcome.clone(),
            unicast: record
                .branches
                .iter()
                .find(|branch| branch.branch == Branch::Unicast)
                .map(|branch| UnicastStatus {
                    pending_outcome: branch.pending_outcome.clone(),
                }),
            decided_outcome: record.decided_outcome.clone(),
            attempts: record
                .branches
                .iter()
                .map(BranchRecord::attempts_made)
                .sum(),
        }
    }
}

impl BranchRecord {
    /// The attempts the branch has made: the number of the last attempt a dispatch or a redelivery created.
    pub fn attempts_made(&self) -> u32 {
        self.dispatched
            .iter()
            .map(|dispatched| dispatched.attempt.get())
            .max()
            .unwrap_or(0)
    }
}

/// A call as listed by `calls()`, with the fields cancel authorization reads.
#[derive(Debug, Clone, PartialEq)]
pub struct CallSummary {
    pub call_id: CallId,
    pub op: OpId,
    pub state: CallState,
    pub tenant: String,
    pub scope: String,
    pub client_id: String,
    pub admitted_at: Ts,
    pub deadline: Ts,
    pub outcome: Option<Outcome>,
}

/// Narrows a calls listing; an absent field matches everything.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallFilter {
    pub op: Option<OpId>,
    pub client_id: Option<String>,
    pub tenant: Option<String>,
    pub state: Option<StateFilter>,
    /// Matches the calls admitted at or after this time.
    pub since: Option<Ts>,
}

/// Which call states a calls listing matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateFilter {
    Is(CallState),
    /// Every state that is not terminal, so one listing finds the calls still in progress.
    NonTerminal,
}

impl StateFilter {
    pub fn matches(self, state: CallState) -> bool {
        match self {
            Self::Is(wanted) => state == wanted,
            Self::NonTerminal => !state.is_terminal(),
        }
    }
}

#[cfg(test)]
#[path = "calls_test.rs"]
mod calls_test;
