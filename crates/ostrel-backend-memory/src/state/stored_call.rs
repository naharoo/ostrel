use bytes::Bytes;
use ostrel_backend::types::{
    AttemptMove, AttemptPhase, AttemptRecord, AttemptResult, AttemptState, BranchRecord, CallMove,
    CallRecord, CallState, CallSummary, CancelMark, CancelResult, Completion, DedupRef,
    DispatchedAttempt, ForwardedToken, InstancePreference, LedTo, Made, Moved, NewCall, Next,
    QueueGroup, RecordEffect, ReportId, ReportedProgress, ScheduledRetry, SessionId, SpanId,
    StoppingMark, StoredResult, UnclaimedEnd, is_sampled, sampled_trace_id,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, GroupName, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    ExchangePattern, Executed, Outcome, OutcomeCode, Progress,
};
use ostrel_values::{NodeId, Ts};

use super::call_effects::{CallEffects, CancelNotice, Enqueue, StoppedAttempt};
use super::call_snapshot::CallSnapshot;
use super::dedup::{RecordKey, Settlement};
use super::outcomes::{
    ReportedResult, ResultOutcome, call_executed, for_attempt, for_call, of_code, of_result,
};
use super::queues::QueuedInvocation;
use super::time::{due_after, retained_until};

/// The stop reasons the Backend gives an attempt it stops by itself; a cancel's reason is the caller's.
const DEADLINE: &str = "DEADLINE";
const ATTEMPT_TIMEOUT: &str = "ATTEMPT_TIMEOUT";
const PROGRESS_TIMEOUT: &str = "PROGRESS_TIMEOUT";
/// Why an attempt is stopped when another attempt of its call won.
const SUPERSEDED: &str = "SUPERSEDED";
/// Why a branch is cancelled when its Broadcast's Collect Policy is decided.
pub(crate) const COLLECT_SATISFIED: &str = "COLLECT_SATISFIED";

/// A unicast call with its one branch and the attempts claimed of it, and the rules of first-wins, attempt
/// currency, stopping and pending outcomes applied to them. A call has one current attempt and, after a retry
/// that stopped its attempt, older live ones: whenever an attempt ends, the call completes only if it won or no
/// other attempt is live and the call has its outcome.
#[derive(Debug)]
pub(crate) struct StoredCall {
    admitted: NewCall,
    snapshot: CallSnapshot,
    /// The call's record without its state, outcome and branches, which `branch` holds.
    record: CallRecord,
    /// The id of the report the record holds and the attempt it was reported for, which tell an entry sent again
    /// from a new report.
    progress_id: Option<(AttemptNumber, ReportId)>,
    /// The branch's record without its attempts.
    branch: BranchRecord,
    attempts: Vec<StoredAttempt>,
    /// The pending outcome came from an attempt or progress timeout, so an explicit cancel replaces it.
    pending_kind: PendingKind,
    deadline_applied: bool,
    /// Where the call's invocation waits while it is queued.
    queued_in: Option<QueuePlace>,
    /// How long the call waits for a responder while it is `WAITING`, and when its entry is due.
    waiting: Option<WaitPlace>,
    /// What the call keeps for attachments once completed, until its results are swept.
    result: Option<StoredResult>,
    /// When the call completed, once it has.
    completed_at: Option<Ts>,
    /// The bytes of the winning result that count against the cache limit of the call's Dedup Record.
    result_size: u64,
    /// The number of the last attempt dispatched, which is how many attempts the call made.
    begun: u32,
    /// When the call's next attempt is due while it backs off.
    retry_due: Option<Ts>,
    /// What the latest retry or redelivery the call made was, for the move of the transition that made it.
    latest_led_to: LedTo,
    /// The instance preference the call was last dispatched with, which an invocation the Backend queues again
    /// (a redelivery, a reselection) keeps.
    prefer: Option<InstancePreference>,
}

/// When a waiting call stops waiting, and when its `Wait` entry is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WaitPlace {
    until: Ts,
    due: Ts,
}

/// What `wait` made of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Waited {
    /// An `ADMITTED` call started to wait.
    Entered,
    /// A call that waited was given another due time.
    Rescheduled,
    /// The same wait was made already.
    Replayed,
}

/// Why an invocation cannot be reselected whatever Backend time it is.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ReselectRefusal {
    #[error("the invocation waits in the unassigned queue, which belongs to no group")]
    Unassigned,
    #[error("the invocation already waits in the queue of group {group}")]
    SameGroup { group: GroupName },
}

/// The queue of the group a queued invocation waits in, and when its queue expiry comes.
#[derive(Debug, Clone)]
struct QueuePlace {
    group: QueueGroup,
    expires_at: Ts,
}

#[derive(Debug)]
struct StoredAttempt {
    record: AttemptRecord,
    /// When the progress interval runs from: the claim, or the latest progress report.
    progress_from: Ts,
    /// The result accepted from the attempt and what it made, for an exact replay.
    accepted: Option<AcceptedResult>,
}

/// A result accepted from an attempt: whether it made the call final and what its end led to, which an exact
/// replay answers again.
#[derive(Debug)]
struct AcceptedResult {
    result: AttemptResult,
    is_final: bool,
    led_to: LedTo,
}

/// Where a call and its attempts were before a transition, to tell what the transition moved.
#[derive(Debug, Clone)]
pub(crate) struct Observed {
    state: CallState,
    phases: Vec<AttemptPhase>,
    retries: u32,
    redeliveries: u32,
}

impl Observed {
    pub(crate) fn state(&self) -> CallState {
        self.state
    }
}

impl StoredAttempt {
    fn is_live(&self) -> bool {
        self.record.ended_at.is_none()
    }

    fn phase(&self) -> AttemptPhase {
        if self.record.ended_at.is_some() {
            AttemptPhase::Ended
        } else if self.record.stopping.is_some() {
            AttemptPhase::Stopping
        } else {
            AttemptPhase::Running
        }
    }

    /// The attempt as a move that changed nothing, which is what a replay reports.
    fn standing(&self, attempt: AttemptRef, op: &OpId) -> AttemptMove {
        let phase = self.phase();
        self.moved_from(attempt, op, phase)
    }

    fn moved_from(&self, attempt: AttemptRef, op: &OpId, left: AttemptPhase) -> AttemptMove {
        let entered = self.phase();
        AttemptMove {
            attempt,
            op: op.clone(),
            group: self.record.group.clone(),
            left,
            entered,
            outcome: self
                .record
                .outcome
                .clone()
                .filter(|_| entered == AttemptPhase::Ended),
        }
    }

    /// A live attempt may be running its handler, so whether it executed is unknown until it ends.
    fn executed(&self) -> Executed {
        self.record
            .outcome
            .as_ref()
            .map_or(Executed::Unknown, Outcome::executed)
    }

    fn end(&mut self, outcome: Outcome, now: Ts) {
        self.record.outcome = Some(outcome);
        self.record.ended_at = Some(now);
    }

    /// Marks the attempt stopping for `reason`; an attempt already stopping keeps its start and takes the later
    /// reason. Whether the attempt started stopping now.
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
}

/// What replaces a pending outcome: a cancel replaces only one of an attempt or progress timeout, which no party
/// has been told yet; the call deadline replaces that one and the end of another attempt that no responder
/// produced, so that every party is told the outcome of the call deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingKind {
    Firm,
    YieldsToCancel,
    EndOfAnotherAttempt,
}

impl PendingKind {
    /// How the end of an attempt other than the one a stop is waiting for stands as a pending outcome: a declared
    /// error is a result the responder produced and is never replaced.
    fn of_end(source: &Outcome) -> Self {
        if source.code() == OutcomeCode::AppError {
            Self::Firm
        } else {
            Self::EndOfAnotherAttempt
        }
    }

    fn yields_at_deadline(self) -> bool {
        self != Self::Firm
    }
}

/// A way a live attempt ends other than by its responder's result.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum AttemptEnd {
    /// Its lease ended.
    Lost,
    /// It was stopping for its call's stop grace.
    StopGraceEnded,
    /// A node decided the outcome.
    Failed(Outcome),
}

/// A timer of a running attempt that ran out, with what the core decided to follow it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum AttemptStop {
    TimedOut(Followed),
    ProgressMissed(Followed),
}

/// What follows an attempt that is stopped for a timer: the call's pending outcome, or the retry that makes the
/// attempt non-current.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Followed {
    Pending(Outcome),
    Retry(Ts),
}

/// A heartbeat of an attempt, with the progress report it carries.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Renewal {
    pub(crate) session_id: SessionId,
    pub(crate) node_id: NodeId,
    pub(crate) lease_expires_at: Ts,
    pub(crate) report: Option<ReportedProgress>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Renewed {
    Gone,
    Live {
        state: AttemptState,
        /// When a missed progress report comes due again, if the report re-armed it.
        progress_due: Option<Ts>,
        reported: bool,
    },
}

impl StoredCall {
    pub(crate) fn new(
        mut admitted: NewCall,
        snapshot: CallSnapshot,
        deadline: Ts,
        now: Ts,
    ) -> Self {
        let record = CallRecord {
            init: admitted.record.clone(),
            forwarded_token: admitted.forwarded_token.take(),
            dedup: admitted.dedup.map(|spec| DedupRef {
                scope_hash: spec.scope_hash,
                key_hash: spec.key_hash,
            }),
            admitted_at: now,
            deadline,
            wait_until: None,
            state: CallState::Admitted,
            cancel: None,
            collect: None,
            branches: Vec::new(),
            decided_outcome: None,
            progress: None,
            outcome: None,
            expires_at: None,
            span_id: admitted.span_id,
        };
        let branch = BranchRecord {
            scheduled_retries: Vec::new(),
            dispatched: Vec::new(),
            branch: Branch::Unicast,
            state: CallState::Admitted,
            current_attempt: AttemptNumber::FIRST,
            retries: 0,
            redeliveries: 0,
            pending_outcome: None,
            outcome: None,
            attempts: Vec::new(),
            queued_group: None,
            passed_over: Vec::new(),
        };
        Self {
            admitted,
            snapshot,
            record,
            progress_id: None,
            branch,
            attempts: Vec::new(),
            pending_kind: PendingKind::Firm,
            deadline_applied: false,
            queued_in: None,
            waiting: None,
            result: None,
            completed_at: None,
            result_size: 0,
            begun: 0,
            retry_due: None,
            latest_led_to: LedTo::Nothing,
            prefer: None,
        }
    }

    /// A branch of a Broadcast: a call of its own that every rule of a unicast call applies to, named `branch`. It
    /// starts with the `retries` its Broadcast spent before the branches existed.
    pub(crate) fn new_branch(
        admitted: NewCall,
        snapshot: CallSnapshot,
        branch: Branch,
        retries: u32,
        deadline: Ts,
        now: Ts,
    ) -> Self {
        let mut stored = Self::new(admitted, snapshot, deadline, now);
        stored.branch.branch = branch;
        stored.branch.retries = retries;
        stored
    }

    /// The deadline the call's shard stamped when it admitted the call.
    pub(crate) fn deadline(&self) -> Ts {
        self.record.deadline
    }

    /// The call as admitted, without its forwarded token, which only [`Self::forwarded_token`] reads.
    pub(crate) fn admitted(&self) -> &NewCall {
        &self.admitted
    }

    /// The user token of the call while it has not ended: the one copy the adapter keeps, deleted by the step
    /// that completes the call, so that nothing built from the call can outlive it.
    pub(crate) fn forwarded_token(&self) -> Option<&ForwardedToken> {
        self.record.forwarded_token.as_ref()
    }

    pub(crate) fn branch(&self) -> &Branch {
        &self.branch.branch
    }

    /// The branch's own outcome, once it is terminal.
    pub(crate) fn branch_outcome(&self) -> Option<&Outcome> {
        self.branch.outcome.as_ref()
    }

    /// The outcome the branch takes once its last live attempt ends.
    pub(crate) fn pending_outcome(&self) -> Option<&Outcome> {
        self.branch.pending_outcome.as_ref()
    }

    /// The response of the branch's winning result, and how many bytes it counts against the cache limit.
    pub(crate) fn winning_result(&self) -> (Vec<u8>, u64) {
        (
            self.result
                .as_ref()
                .map_or_else(Vec::new, |result| result.payload.clone()),
            self.result_size,
        )
    }

    /// The group whose queue holds the branch's invocation, if it waits in one.
    fn queued_group(&self) -> Option<GroupName> {
        match &self.queued_in.as_ref()?.group {
            QueueGroup::Group(group) => Some(group.clone()),
            QueueGroup::Unassigned => None,
        }
    }

    /// The branch with its attempts, as a call record lists it.
    pub(crate) fn branch_record(&self) -> BranchRecord {
        BranchRecord {
            attempts: self
                .attempts
                .iter()
                .map(|attempt| attempt.record.clone())
                .collect(),
            queued_group: self.queued_group(),
            ..self.branch.clone()
        }
    }

    /// Cancels the branch because its Broadcast's Collect Policy is decided: a branch with no live attempt ends
    /// at once, `CANCELLED` and not executed; one with live attempts stops them with that outcome pending.
    pub(crate) fn stop_for_collect(&mut self, now: Ts) -> CallEffects {
        let source = Outcome {
            detail_code: COLLECT_SATISFIED.to_owned(),
            ..of_code(OutcomeCode::Cancelled)
        };
        if self.branch.state == CallState::Completed {
            return CallEffects::default();
        }
        if self.has_live_attempt() {
            self.offer_pending(&source, PendingKind::Firm);
            self.stop_live_attempts(COLLECT_SATISFIED, now)
        } else {
            self.complete_unclaimed(&source, now).1
        }
    }

    pub(crate) fn snapshot(&self) -> &CallSnapshot {
        &self.snapshot
    }

    pub(crate) fn state(&self) -> CallState {
        self.branch.state
    }

    /// The call as a calls listing shows it.
    pub(crate) fn summary(&self) -> CallSummary {
        let init = &self.admitted.record;
        CallSummary {
            call_id: self.admitted.call_id,
            op: self.admitted.op.clone(),
            state: self.branch.state,
            tenant: init.tenant.clone(),
            scope: init.scope.clone(),
            client_id: init.client_id.clone(),
            admitted_at: self.record.admitted_at,
            deadline: self.record.deadline,
            outcome: self.branch.outcome.clone(),
        }
    }

    pub(crate) fn record(&self) -> CallRecord {
        CallRecord {
            state: self.branch.state,
            outcome: self.branch.outcome.clone(),
            branches: vec![BranchRecord {
                attempts: self
                    .attempts
                    .iter()
                    .map(|attempt| attempt.record.clone())
                    .collect(),
                queued_group: self.queued_group(),
                ..self.branch.clone()
            }],
            ..self.record.clone()
        }
    }

    pub(crate) fn observe(&self) -> Observed {
        Observed {
            state: self.branch.state,
            phases: self.attempts.iter().map(StoredAttempt::phase).collect(),
            retries: self.branch.retries,
            redeliveries: self.branch.redeliveries,
        }
    }

    /// What the transition since `before` made: the call's state and outcome, and each attempt whose phase
    /// changed.
    pub(crate) fn moved_since(&self, before: &Observed) -> Moved {
        let attempts = self
            .attempts
            .iter()
            .zip(&before.phases)
            .filter(|(attempt, left)| attempt.phase() != **left)
            .map(|(attempt, left)| {
                attempt.moved_from(
                    self.attempt_ref(attempt.record.attempt),
                    &self.admitted.op,
                    *left,
                )
            })
            .collect();
        Moved {
            made: Made::New,
            call: CallMove {
                led_to: self.led_to_since(before),
                ..self.call_move(before.state, self.branch.state, self.branch.outcome.clone())
            },
            attempts,
        }
    }

    /// What the transition since `before` led to: the retry or redelivery it made, if it made one.
    fn led_to_since(&self, before: &Observed) -> LedTo {
        if self.branch.retries > before.retries || self.branch.redeliveries > before.redeliveries {
            self.latest_led_to.clone()
        } else {
            LedTo::Nothing
        }
    }

    /// What a request reports that found its transition made already: the call and the attempts chosen by
    /// `involved` stand where they are.
    fn replayed(&self, involved: impl Fn(&StoredAttempt) -> bool) -> Moved {
        Moved {
            made: Made::Replay,
            call: self.call_move(
                self.branch.state,
                self.branch.state,
                self.branch.outcome.clone(),
            ),
            attempts: self
                .attempts
                .iter()
                .filter(|attempt| involved(attempt))
                .map(|attempt| {
                    attempt.standing(self.attempt_ref(attempt.record.attempt), &self.admitted.op)
                })
                .collect(),
        }
    }

    /// A move of this call from `left` to `entered`, which names whose call it is.
    pub(crate) fn call_move(
        &self,
        left: CallState,
        entered: CallState,
        outcome: Option<Outcome>,
    ) -> CallMove {
        CallMove {
            led_to: LedTo::Nothing,
            sampled: is_sampled(self.admitted.record.trace.as_ref()),
            trace_id: sampled_trace_id(self.admitted.record.trace.as_ref()),
            op: self.admitted.op.clone(),
            exchange_pattern: self.snapshot.exchange_pattern,
            admitted_at: self.record.admitted_at,
            left,
            entered,
            outcome,
        }
    }

    pub(crate) fn current_attempt(&self) -> AttemptRef {
        self.attempt_ref(self.branch.current_attempt)
    }

    fn attempt_ref(&self, attempt: AttemptNumber) -> AttemptRef {
        AttemptRef {
            call_id: self.admitted.call_id,
            branch: self.branch.branch.clone(),
            attempt,
        }
    }

    /// What the call's completion does to the Dedup Record it claimed; none for a call that claimed none or has
    /// not completed.
    pub(crate) fn dedup_settlement(&self) -> Option<Settlement> {
        let spec = self.admitted.dedup?;
        let terms = self.snapshot.dedup?;
        let outcome = self.branch.outcome.as_ref()?;
        let completed_at = self.completed_at?;
        Some(Settlement {
            key: RecordKey::of(&self.admitted.op, &spec),
            call_id: self.admitted.call_id,
            effect: RecordEffect::of(outcome, self.result_size, &terms),
            expires_at: terms
                .expiry(self.record.admitted_at, completed_at)
                .unwrap_or(completed_at),
        })
    }

    pub(crate) fn completed_at(&self) -> Option<Ts> {
        self.completed_at
    }

    /// Whether the call is past its `expires_at`, after which every read treats it as absent.
    pub(crate) fn is_expired(&self, now: Ts) -> bool {
        self.record
            .expires_at
            .is_some_and(|expires_at| expires_at <= now)
    }

    /// The result kept for attachments: the final outcome, with the response of an `OK`. None until the call
    /// completes, and once its result was dropped.
    pub(crate) fn result(&self) -> Option<StoredResult> {
        self.result.clone()
    }

    /// Drops the kept result; whether there was one.
    pub(crate) fn drop_result(&mut self) -> bool {
        self.result.take().is_some()
    }

    pub(crate) fn queue(
        &mut self,
        attempt: AttemptNumber,
        group: QueueGroup,
        expires_at: Ts,
        span_id: SpanId,
        now: Ts,
    ) -> QueuedInvocation {
        self.branch.dispatched.push(DispatchedAttempt {
            attempt,
            span_id,
            queued_at: now,
            unclaimed_end: None,
        });
        self.waiting = None;
        self.retry_due = None;
        self.branch.current_attempt = attempt;
        self.branch.passed_over.clear();
        self.begun = attempt.get();
        self.branch.state = CallState::Queued;
        self.queued_in = Some(QueuePlace {
            group: group.clone(),
            expires_at,
        });
        QueuedInvocation {
            op: self.admitted.op.clone(),
            group,
            attempt_ref: self.current_attempt(),
        }
    }

    /// The id of the span of `attempt`, the one its dispatch carried.
    pub(crate) fn span_id_of(&self, attempt: AttemptNumber) -> Option<SpanId> {
        self.branch.span_id_of(attempt)
    }

    /// Whether the call backs off for a retry that is not due at `now`.
    pub(crate) fn retry_is_pending(&self, now: Ts) -> bool {
        self.branch.state == CallState::Backoff && self.retry_due.is_some_and(|due| due > now)
    }

    /// Whether a dispatch of `attempt` applies: to a call that is `ADMITTED` or `WAITING`, or to one in `BACKOFF`
    /// whose current attempt it is.
    pub(crate) fn accepts_dispatch_of(&self, attempt: AttemptNumber) -> bool {
        match self.branch.state {
            CallState::Admitted | CallState::Waiting => true,
            CallState::Backoff => self.branch.current_attempt == attempt,
            CallState::Queued | CallState::Running | CallState::Completed => false,
        }
    }

    /// Whether the attempt is live and its lease has not passed by `now`, so that it counts against its group's
    /// limit.
    pub(crate) fn holds_group_place(&self, attempt_ref: &AttemptRef, now: Ts) -> bool {
        self.attempt_index(attempt_ref)
            .and_then(|index| self.attempts.get(index))
            .is_some_and(|attempt| attempt.is_live() && attempt.record.lease_expires_at > now)
    }

    /// The end of the lease of the attempt if it has not ended.
    pub(crate) fn live_lease(&self, attempt_ref: &AttemptRef) -> Option<Ts> {
        self.attempt_index(attempt_ref)
            .and_then(|index| self.attempts.get(index))
            .filter(|attempt| attempt.is_live())
            .map(|attempt| attempt.record.lease_expires_at)
    }

    /// Whether a claimed attempt of the call has not ended, current or not.
    pub(crate) fn has_live_attempt(&self) -> bool {
        self.attempts.iter().any(StoredAttempt::is_live)
    }

    /// Waits for a responder until `until`, with the `Wait` entry due at `due`. The caller has checked that the
    /// call is `ADMITTED` or `WAITING`.
    pub(crate) fn wait(&mut self, until: Ts, due: Ts) -> Waited {
        let place = WaitPlace { until, due };
        let step = if self.branch.state == CallState::Admitted {
            Waited::Entered
        } else if self.waiting == Some(place) {
            Waited::Replayed
        } else {
            Waited::Rescheduled
        };
        if step != Waited::Replayed {
            self.waiting = Some(place);
            self.record.wait_until = Some(until);
            self.branch.state = CallState::Waiting;
        }
        step
    }

    /// What a request reports that found its transition made already, for a call that has no attempt.
    pub(crate) fn replayed_move(&self) -> Moved {
        self.replayed(|_| false)
    }

    pub(crate) fn expire_wait(&mut self, next: &Next, now: Ts) -> Option<CallEffects> {
        let place = self
            .waiting
            .filter(|_| self.branch.state == CallState::Waiting)?;
        (place.until <= now && now < self.record.deadline).then_some(())?;
        Some(self.end_unclaimed(&of_code(OutcomeCode::NoResponders), next, now))
    }

    /// Runs the claimed attempt.
    pub(crate) fn start(&mut self, attempt: AttemptRecord) {
        self.queued_in = None;
        self.branch.state = CallState::Running;
        self.attempts.push(StoredAttempt {
            progress_from: attempt.claimed_at,
            record: attempt,
            accepted: None,
        });
    }

    pub(crate) fn complete_unclaimed(
        &mut self,
        source: &Outcome,
        now: Ts,
    ) -> (Outcome, CallEffects) {
        let mut effects = CallEffects::default();
        let outcome = self.complete(source, Decider::Other, now, &mut effects);
        (outcome, effects)
    }

    /// Ends an attempt nobody claimed with `source`: the call backs off if `next` retries, else it ends as
    /// `end_call_by` says.
    fn end_unclaimed(&mut self, source: &Outcome, next: &Next, now: Ts) -> CallEffects {
        match next {
            Next::RetryAt(at) => {
                let mut effects = CallEffects {
                    dequeued: self.end_queued(source, now),
                    ..CallEffects::default()
                };
                self.back_off(*at, source.clone(), now, &mut effects);
                effects
            }
            Next::Final | Next::Redeliver { .. } | Next::Stop { .. } | Next::StopAndRetryAt(_) => {
                self.end_call_by(source, now)
            }
        }
    }

    /// Ends the call with `source`: at once if no attempt is live, else as its pending outcome while its live
    /// attempts stop.
    fn end_call_by(&mut self, source: &Outcome, now: Ts) -> CallEffects {
        self.end_call_for(source, source.code().as_str_name(), now)
    }

    /// Ends the call with `source` as `end_call_by` does, telling the attempts it stops `reason`.
    fn end_call_for(&mut self, source: &Outcome, reason: &str, now: Ts) -> CallEffects {
        if self.has_live_attempt() {
            self.offer_pending(source, PendingKind::of_end(source));
            self.stop_live_attempts(reason, now)
        } else {
            self.complete_unclaimed(source, now).1
        }
    }

    /// Ends the call's stream with `source`, telling the attempts it stops `reason`.
    pub(crate) fn end_stream(&mut self, source: &Outcome, reason: &str, now: Ts) -> CallEffects {
        self.end_call_for(source, reason, now)
    }

    /// Whether a pending outcome says the call is ending already: it ends when its live attempts do.
    pub(crate) fn is_ending(&self) -> bool {
        self.branch.pending_outcome.is_some()
    }

    /// Whether the call is of an exchange pattern that streams.
    pub(crate) fn is_streaming(&self) -> bool {
        self.snapshot.exchange_pattern != ExchangePattern::RequestResponse
    }

    /// The retries the call scheduled so far.
    pub(crate) fn scheduled_retries(&self) -> Vec<ScheduledRetry> {
        self.branch.scheduled_retries.clone()
    }

    /// Lists `retries`, scheduled before this branch existed, as the first of its own.
    pub(crate) fn keep_scheduled_retries(&mut self, retries: Vec<ScheduledRetry>) {
        self.branch.scheduled_retries = retries;
    }

    /// The invocation the call has queued, which is no longer wanted because its attempt ended with `outcome` at
    /// `now`, nobody having claimed it.
    fn end_queued(&mut self, outcome: &Outcome, now: Ts) -> Option<QueuedInvocation> {
        let queued = self.take_queued()?;
        let current = self.branch.current_attempt;
        let group = match &queued.group {
            QueueGroup::Group(group) => Some(group.clone()),
            QueueGroup::Unassigned => None,
        };
        if let Some(dispatched) = self
            .branch
            .dispatched
            .iter_mut()
            .find(|dispatched| dispatched.attempt == current)
        {
            dispatched.unclaimed_end = Some(UnclaimedEnd {
                at: now,
                outcome: outcome.clone(),
                group,
            });
        }
        Some(queued)
    }

    /// The invocation the call has queued, which is no longer wanted.
    fn take_queued(&mut self) -> Option<QueuedInvocation> {
        let place = self.queued_in.take()?;
        Some(QueuedInvocation {
            op: self.admitted.op.clone(),
            group: place.group,
            attempt_ref: self.current_attempt(),
        })
    }

    /// Sends the call to `BACKOFF` with its next attempt due at `at`: the attempt that ended, or never started,
    /// is followed by the next number.
    fn back_off(&mut self, at: Ts, retried_after: Outcome, now: Ts, effects: &mut CallEffects) {
        self.waiting = None;
        self.branch.current_attempt = following(self.branch.current_attempt);
        self.latest_led_to = LedTo::Retry {
            outcome: retried_after,
            attempt: self.branch.current_attempt,
            at,
        };
        self.branch.retries += 1;
        self.branch.scheduled_retries.push(ScheduledRetry {
            attempt: self.branch.current_attempt,
            scheduled_at: now,
            due_at: at,
        });
        self.branch.state = CallState::Backoff;
        self.retry_due = Some(at);
        effects.schedule_retry = Some(at);
        effects.changed = Some(CallState::Backoff);
    }

    /// Remembers the instance preference the call is dispatched with, for the invocations the Backend queues again.
    pub(crate) fn dispatched_preferring(&mut self, prefer: Option<InstancePreference>) {
        self.prefer = prefer;
    }

    /// Queues the next attempt at once in `group` until `queue_expires_at`.
    fn redeliver(
        &mut self,
        group: GroupName,
        queue_expires_at: Ts,
        span_id: SpanId,
        now: Ts,
        effects: &mut CallEffects,
    ) {
        let attempt = following(self.branch.current_attempt);
        self.latest_led_to = LedTo::Redelivery {
            group: group.clone(),
        };
        self.branch.redeliveries += 1;
        let invocation = self.queue(
            attempt,
            QueueGroup::Group(group),
            queue_expires_at,
            span_id,
            now,
        );
        effects.enqueue = Some(Enqueue {
            invocation,
            expires_at: queue_expires_at,
            enqueued_at: now,
            prefer: self.prefer.clone(),
        });
        effects.changed = Some(CallState::Queued);
    }

    /// Sends a call that has not claimed its current attempt to `BACKOFF`; `None` for a call in another state.
    fn pre_claim_retry(&mut self, at: Ts, source: &Outcome, now: Ts) -> Option<CallEffects> {
        match self.branch.state {
            CallState::Admitted | CallState::Waiting | CallState::Backoff => {}
            CallState::Queued | CallState::Running | CallState::Completed => return None,
        }
        let mut effects = CallEffects::default();
        self.back_off(at, source.clone(), now, &mut effects);
        Some(effects)
    }

    pub(crate) fn expire_queued(
        &mut self,
        attempt_ref: &AttemptRef,
        source: &Outcome,
        next: &Next,
        now: Ts,
    ) -> Option<CallEffects> {
        let place = self
            .queued_in
            .as_ref()
            .filter(|_| self.branch.state == CallState::Queued)
            .filter(|_| *attempt_ref == self.current_attempt())?;
        (place.expires_at <= now && now < self.record.deadline).then_some(())?;
        Some(self.end_unclaimed(source, next, now))
    }

    /// Moves the invocation of the call's current attempt from the queue of its group to the queue of `group`,
    /// once its queue expiry has come and the deadline has not. One that has moved on, or whose expiry has not come
    /// (a reselection sent again finds the new expiry not come), is stale; one waiting in the unassigned queue, or
    /// still in `group` at its expiry, refuses.
    pub(crate) fn reselect(
        &mut self,
        attempt_ref: &AttemptRef,
        group: &GroupName,
        queue_expires_at: Ts,
        now: Ts,
    ) -> Result<Option<CallEffects>, ReselectRefusal> {
        let Some(place) = self
            .queued_in
            .as_ref()
            .filter(|_| self.branch.state == CallState::Queued)
            .filter(|_| *attempt_ref == self.current_attempt())
        else {
            return Ok(None);
        };
        if !(place.expires_at <= now && now < self.record.deadline) {
            return Ok(None);
        }
        let QueueGroup::Group(left) = &place.group else {
            return Err(ReselectRefusal::Unassigned);
        };
        if left == group {
            return Err(ReselectRefusal::SameGroup {
                group: group.clone(),
            });
        }
        let left = left.clone();
        let dequeued = self.take_queued();
        self.branch.passed_over.push(left);
        self.queued_in = Some(QueuePlace {
            group: QueueGroup::Group(group.clone()),
            expires_at: queue_expires_at,
        });
        Ok(Some(CallEffects {
            dequeued,
            enqueue: Some(Enqueue {
                invocation: QueuedInvocation {
                    op: self.admitted.op.clone(),
                    group: QueueGroup::Group(group.clone()),
                    attempt_ref: self.current_attempt(),
                },
                expires_at: queue_expires_at,
                enqueued_at: now,
                prefer: self.prefer.clone(),
            }),
            ..CallEffects::default()
        }))
    }

    fn complete(
        &mut self,
        source: &Outcome,
        decider: Decider,
        now: Ts,
        effects: &mut CallEffects,
    ) -> Outcome {
        let (won, response, size) = match decider {
            Decider::WinningResult { response, size } => (true, response, size),
            Decider::Other => (false, Bytes::new(), 0),
        };
        if won {
            self.supersede_live_attempts(now, effects);
        }
        effects.cancel_retry |= self.retry_due.take().is_some();
        self.waiting = None;
        let outcome = self.call_outcome(source, won);
        let queued_end = if won {
            for_attempt(&of_code(OutcomeCode::Cancelled), Executed::No)
        } else {
            outcome.clone()
        };
        effects.dequeued = self
            .end_queued(&queued_end, now)
            .or(effects.dequeued.take());
        self.branch.state = CallState::Completed;
        self.branch.pending_outcome = None;
        self.branch.outcome = Some(outcome.clone());
        self.record.forwarded_token = None;
        self.completed_at = Some(now);
        self.result_size = size;
        self.record.expires_at = self.expiry_after_completion(now);
        self.result = Some(StoredResult {
            outcome: Some(outcome.clone()),
            payload: response.to_vec(),
            branches: Vec::new(),
        });
        effects.changed = Some(CallState::Completed);
        outcome
    }

    /// Ends every attempt still live once another attempt won, and tells each one's node to cancel it.
    fn supersede_live_attempts(&mut self, now: Ts, effects: &mut CallEffects) {
        let call_id = self.admitted.call_id;
        let branch = self.branch.branch.clone();
        for attempt in self.attempts.iter_mut().filter(|attempt| attempt.is_live()) {
            let attempt_ref = AttemptRef {
                call_id,
                branch: branch.clone(),
                attempt: attempt.record.attempt,
            };
            attempt.end(
                for_attempt(&of_code(OutcomeCode::Cancelled), Executed::Unknown),
                now,
            );
            effects.ended.push(attempt_ref.clone());
            effects.cancels.push(CancelNotice {
                attempt_ref,
                node_id: attempt.record.node_id,
                reason: SUPERSEDED.to_owned(),
            });
        }
    }

    /// When the completed call expires: once it has kept its result for its result retention, and no sooner than
    /// the Dedup Record it keeps. None if that is beyond Backend time.
    fn expiry_after_completion(&self, now: Ts) -> Option<Ts> {
        let retained = retained_until(now, self.snapshot.result_retention);
        match self.dedup_settlement() {
            Some(Settlement {
                effect: RecordEffect::Complete { .. },
                expires_at,
                ..
            }) => retained.map(|retained| retained.max(expires_at)),
            Some(Settlement {
                effect: RecordEffect::Release,
                ..
            })
            | None => retained,
        }
    }

    fn call_outcome(&self, source: &Outcome, won: bool) -> Outcome {
        let executed = call_executed(won, self.attempts.iter().map(StoredAttempt::executed));
        for_call(source, self.admitted.call_id, self.begun, executed)
    }

    pub(crate) fn complete_result(
        &mut self,
        attempt_ref: &AttemptRef,
        reported: ReportedResult,
        next: &Next,
        now: Ts,
    ) -> (Completion, CallEffects) {
        let unchanged = |completion| (completion, CallEffects::default());
        let before = self.observe();
        let Some(index) = self.attempt_index(attempt_ref) else {
            return unchanged(Completion::Gone);
        };
        let replayed = self
            .attempts
            .get(index)
            .and_then(|attempt| attempt.accepted.as_ref())
            .filter(|accepted| &accepted.result == reported.result())
            .map(|accepted| (accepted.is_final, accepted.led_to.clone()));
        if let Some((is_final, led_to)) = replayed {
            let mut moved = self.replayed(|attempt| attempt.record.attempt == attempt_ref.attempt);
            moved.call.led_to = led_to;
            return unchanged(Completion::Accepted { is_final, moved });
        }
        if self.branch.outcome.is_some() {
            return unchanged(Completion::AlreadyCompleted);
        }
        let Some(attempt) = self
            .attempts
            .get_mut(index)
            .filter(|attempt| attempt.is_live())
        else {
            return unchanged(Completion::Gone);
        };
        let ResultOutcome { outcome, wins } =
            of_result(&reported, attempt.record.stopping.is_some());
        let result = reported.into_result();
        let decider = wins.then(|| Decider::WinningResult {
            response: response_of(&result),
            size: result.size(),
        });
        let group = attempt.record.group.clone();
        attempt.end(outcome.clone(), now);
        attempt.accepted = Some(AcceptedResult {
            result,
            is_final: false,
            led_to: LedTo::Nothing,
        });
        let effects = self.after_attempt_end(attempt_ref, &group, &outcome, decider, next, now);
        let is_final = self.branch.outcome.is_some();
        let moved = self.moved_since(&before);
        if let Some(accepted) = self
            .attempts
            .get_mut(index)
            .and_then(|attempt| attempt.accepted.as_mut())
        {
            accepted.is_final = is_final;
            accepted.led_to = moved.call.led_to.clone();
        }
        let completion = Completion::Accepted { is_final, moved };
        (completion, effects)
    }

    /// What the end of an attempt, already recorded, does to its call, current attempt or not. A winning result
    /// completes the call; otherwise a pending outcome becomes final once no attempt is live, and an attempt that
    /// is no longer current ends only itself. The end of the current attempt follows `next`.
    fn after_attempt_end(
        &mut self,
        ended: &AttemptRef,
        group: &GroupName,
        source: &Outcome,
        win: Option<Decider>,
        next: &Next,
        now: Ts,
    ) -> CallEffects {
        let mut effects = CallEffects {
            ended: vec![ended.clone()],
            ..CallEffects::default()
        };
        if let Some(decider) = win {
            self.complete(source, decider, now, &mut effects);
            return effects;
        }
        self.end_yielding_at_deadline(now);
        if let Some(pending) = self.branch.pending_outcome.clone() {
            if !self.has_live_attempt() {
                self.complete(&pending, Decider::Other, now, &mut effects);
            }
            return effects;
        }
        if ended.attempt != self.branch.current_attempt {
            return effects;
        }
        match next {
            Next::RetryAt(at) => {
                let retried_after = self.outcome_of(ended).unwrap_or_else(|| source.clone());
                self.back_off(*at, retried_after, now, &mut effects);
            }
            Next::Redeliver {
                queue_expires_at,
                span_id,
            } => {
                self.redeliver(
                    group.clone(),
                    *queue_expires_at,
                    *span_id,
                    now,
                    &mut effects,
                );
                if let Some(attempt) = self
                    .attempts
                    .iter_mut()
                    .find(|attempt| attempt.record.attempt == ended.attempt)
                {
                    attempt.record.redelivered = true;
                }
            }
            Next::Final | Next::Stop { .. } | Next::StopAndRetryAt(_) => {
                if self.has_live_attempt() {
                    self.offer_pending(source, PendingKind::of_end(source));
                    let stop = self.stop_live_attempts(source.code().as_str_name(), now);
                    effects.absorb(stop);
                } else {
                    self.complete(source, Decider::Other, now, &mut effects);
                }
            }
        }
        effects
    }

    /// A pending outcome a timer set, or the end of another attempt that is no produced result, becomes at the
    /// call deadline the `DEADLINE_EXCEEDED` the call deadline decides, whether or not the deadline was applied
    /// yet.
    fn end_yielding_at_deadline(&mut self, now: Ts) {
        if self.pending_kind.yields_at_deadline() && now >= self.record.deadline {
            self.branch.pending_outcome = None;
            self.offer_pending(&of_code(OutcomeCode::DeadlineExceeded), PendingKind::Firm);
        }
    }

    /// The outcome the attempt ended with.
    fn outcome_of(&self, attempt_ref: &AttemptRef) -> Option<Outcome> {
        let index = self.attempt_index(attempt_ref)?;
        self.attempts.get(index)?.record.outcome.clone()
    }

    fn attempt_index(&self, attempt_ref: &AttemptRef) -> Option<usize> {
        if attempt_ref.branch != self.branch.branch {
            return None;
        }
        self.attempts
            .iter()
            .position(|attempt| attempt.record.attempt == attempt_ref.attempt)
    }

    fn live_attempt_mut(&mut self, attempt_ref: &AttemptRef) -> Option<&mut StoredAttempt> {
        let index = self.attempt_index(attempt_ref)?;
        self.attempts
            .get_mut(index)
            .filter(|attempt| attempt.is_live())
    }

    pub(crate) fn end_attempt(
        &mut self,
        attempt_ref: &AttemptRef,
        end: &AttemptEnd,
        next: &Next,
        now: Ts,
    ) -> Option<CallEffects> {
        let stop_grace = self.snapshot.stop_grace;
        let pending = self.branch.pending_outcome.clone();
        let attempt = self.live_attempt_mut(attempt_ref)?;
        let outcome = match end {
            AttemptEnd::Lost => {
                (now >= attempt.record.lease_expires_at).then_some(())?;
                of_code(OutcomeCode::ResponderLost)
            }
            AttemptEnd::StopGraceEnded => {
                let stopping = attempt.record.stopping.as_ref()?;
                (now >= due_after(stopping.since, stop_grace?)?).then_some(())?;
                pending.unwrap_or_else(|| stop_grace_outcome(&stopping.reason))
            }
            AttemptEnd::Failed(outcome) => outcome.clone(),
        };
        let group = attempt.record.group.clone();
        attempt.end(for_attempt(&outcome, Executed::Unknown), now);
        Some(self.after_attempt_end(attempt_ref, &group, &outcome, None, next, now))
    }

    pub(crate) fn stop_attempt(
        &mut self,
        attempt_ref: &AttemptRef,
        stop: &AttemptStop,
        now: Ts,
    ) -> Option<CallEffects> {
        let attempt = self
            .live_attempt_mut(attempt_ref)
            .filter(|attempt| attempt.record.stopping.is_none())?;
        let (runs_from, timer, reason, followed) = match stop {
            AttemptStop::TimedOut(followed) => (
                attempt.record.claimed_at,
                self.snapshot.attempt_timeout,
                ATTEMPT_TIMEOUT,
                followed,
            ),
            AttemptStop::ProgressMissed(followed) => (
                attempt.progress_from,
                self.snapshot.progress_interval,
                PROGRESS_TIMEOUT,
                followed,
            ),
        };
        (now >= due_after(runs_from, timer?)?).then_some(())?;
        match followed {
            Followed::Pending(pending) => {
                self.offer_pending(pending, PendingKind::YieldsToCancel);
                Some(self.stop_live_attempts(reason, now))
            }
            Followed::Retry(at) => Some(self.stop_and_retry(attempt_ref, reason, *at, now)),
        }
    }

    /// Stops the attempt for `reason` and sends the call to `BACKOFF`: the attempt stays live, no longer current.
    fn stop_and_retry(
        &mut self,
        attempt_ref: &AttemptRef,
        reason: &str,
        at: Ts,
        now: Ts,
    ) -> CallEffects {
        let mut effects = CallEffects::default();
        if let Some(index) = self.attempt_index(attempt_ref) {
            self.stop_one(index, reason, now, &mut effects);
        }
        self.back_off(at, stop_grace_outcome(reason), now, &mut effects);
        effects
    }

    /// Stops the running call at its deadline; `None` once it was applied.
    pub(crate) fn stop_at_deadline(&mut self, now: Ts) -> Option<CallEffects> {
        if self.deadline_applied {
            return None;
        }
        self.deadline_applied = true;
        if self.pending_kind.yields_at_deadline() {
            self.branch.pending_outcome = None;
        }
        self.offer_pending(&of_code(OutcomeCode::DeadlineExceeded), PendingKind::Firm);
        Some(CallEffects {
            deadline_handled: true,
            ..self.stop_live_attempts(DEADLINE, now)
        })
    }

    /// Fails the call's unclaimed `attempt`, which the failing party read as the current one. It applies once: to
    /// the current attempt of a call with nothing running or queued, whose wait if it waits has ended unless the
    /// failure is `INCOMPLETE`, whose retry if it backs off is due, before the deadline, whose own handling decides from then on.
    pub(crate) fn fail_unclaimed(
        &mut self,
        attempt: AttemptNumber,
        source: &Outcome,
        next: &Next,
        now: Ts,
    ) -> Option<CallEffects> {
        let unclaimed = matches!(
            self.branch.state,
            CallState::Admitted | CallState::Waiting | CallState::Backoff
        );
        let waiting_still = self.branch.state == CallState::Waiting
            && source.code() != OutcomeCode::Incomplete
            && self.waiting.is_some_and(|place| now < place.until);
        let applies = unclaimed
            && !waiting_still
            && self.branch.current_attempt == attempt
            && !self.retry_is_pending(now)
            && now < self.record.deadline;
        applies.then_some(())?;
        self.fail(source, next, now)
    }

    pub(crate) fn fail(&mut self, source: &Outcome, next: &Next, now: Ts) -> Option<CallEffects> {
        if self.branch.outcome.is_some() {
            return None;
        }
        match next {
            Next::RetryAt(at) => self.pre_claim_retry(*at, source, now),
            Next::Final | Next::Redeliver { .. } | Next::Stop { .. } | Next::StopAndRetryAt(_) => {
                Some(self.end_call_by(source, now))
            }
        }
    }

    pub(crate) fn cancel(&mut self, mark: CancelMark, now: Ts) -> (CancelResult, CallEffects) {
        let call_id = self.admitted.call_id;
        let before = self.observe();
        if let Some(outcome) = self.branch.outcome.clone() {
            let moved = self.replayed(|_| false);
            return (
                CancelResult::Finished {
                    call_id,
                    outcome,
                    moved,
                },
                CallEffects::default(),
            );
        }
        if self.has_live_attempt() {
            if self.record.cancel.is_some() {
                let moved = self.replayed(StoredAttempt::is_live);
                return (
                    CancelResult::Stopping { call_id, moved },
                    CallEffects::default(),
                );
            }
            let reason = mark.reason.clone();
            self.record.cancel = Some(mark);
            self.end_yielding_at_deadline(now);
            if self.pending_kind == PendingKind::YieldsToCancel {
                self.branch.pending_outcome = None;
            }
            self.offer_pending(&of_code(OutcomeCode::Cancelled), PendingKind::Firm);
            let effects = self.stop_live_attempts(&reason, now);
            let moved = self.moved_since(&before);
            return (CancelResult::Stopping { call_id, moved }, effects);
        }
        self.record.cancel = Some(mark);
        let (outcome, effects) = self.complete_unclaimed(&of_code(OutcomeCode::Cancelled), now);
        let moved = self.moved_since(&before);
        (
            CancelResult::Finished {
                call_id,
                outcome,
                moved,
            },
            effects,
        )
    }

    /// The first pending outcome wins: `source` becomes the pending outcome only if there is none.
    fn offer_pending(&mut self, source: &Outcome, kind: PendingKind) {
        if self.branch.pending_outcome.is_none() {
            self.branch.pending_outcome = Some(self.call_outcome(source, false));
            self.pending_kind = kind;
        }
    }

    fn stop_live_attempts(&mut self, reason: &str, now: Ts) -> CallEffects {
        let mut effects = CallEffects {
            changed: Some(CallState::Running),
            dequeued: self.end_queued(
                &for_attempt(&of_code(OutcomeCode::Cancelled), Executed::No),
                now,
            ),
            cancel_retry: self.retry_due.take().is_some(),
            ..CallEffects::default()
        };
        self.waiting = None;
        self.branch.state = CallState::Running;
        for index in 0..self.attempts.len() {
            if self.attempts.get(index).is_some_and(StoredAttempt::is_live) {
                self.stop_one(index, reason, now, &mut effects);
            }
        }
        effects
    }

    /// Marks the live attempt at `index` stopping for `reason`, or gives it the later reason if it is stopping
    /// already, and sends its node a cancel.
    fn stop_one(&mut self, index: usize, reason: &str, now: Ts, effects: &mut CallEffects) {
        let call_id = self.admitted.call_id;
        let branch = self.branch.branch.clone();
        let stop_grace_due = self
            .snapshot
            .stop_grace
            .and_then(|stop_grace| due_after(now, stop_grace));
        let Some(attempt) = self.attempts.get_mut(index) else {
            return;
        };
        let attempt_ref = AttemptRef {
            call_id,
            branch,
            attempt: attempt.record.attempt,
        };
        if attempt.stop(reason, now) {
            effects.stopped.push(StoppedAttempt {
                attempt_ref: attempt_ref.clone(),
                stop_grace_due,
            });
        }
        effects.cancels.push(CancelNotice {
            attempt_ref,
            node_id: attempt.record.node_id,
            reason: reason.to_owned(),
        });
    }

    /// The report the record holds, with the time it was recorded at.
    pub(crate) fn recorded_progress(&self) -> Option<Progress> {
        self.record.progress.clone()
    }

    /// Renews a live attempt's lease and moves it to the reporting Session and node, recording the progress
    /// report it carries. An attempt whose lease has ended by Backend time, or that the reporting Session does
    /// not hold (`holds` says which attempts it holds), is gone to that Session, though nothing ended it.
    pub(crate) fn renew(
        &mut self,
        attempt_ref: &AttemptRef,
        renewal: &Renewal,
        holds: &dyn Fn(&AttemptRecord) -> bool,
        now: Ts,
    ) -> Renewed {
        let progress_interval = self.snapshot.progress_interval;
        let recorded_id = self.progress_id;
        let fresh = renewal
            .report
            .as_ref()
            .filter(|sent| recorded_id != Some((attempt_ref.attempt, sent.id)));
        let Some(attempt) = self
            .live_attempt_mut(attempt_ref)
            .filter(|attempt| attempt.record.lease_expires_at > now && holds(&attempt.record))
        else {
            return Renewed::Gone;
        };
        attempt.record.session_id = renewal.session_id.clone();
        attempt.record.node_id = renewal.node_id;
        attempt.record.lease_expires_at = renewal.lease_expires_at;
        let stop_reason = attempt
            .record
            .stopping
            .as_ref()
            .map(|stopping| stopping.reason.clone());
        let reported = fresh.is_some();
        if reported {
            attempt.progress_from = now;
        }
        let progress_due = progress_interval
            .filter(|_| reported && stop_reason.is_none())
            .and_then(|interval| due_after(now, interval));
        if let Some(report) = fresh {
            self.record.progress = Some(Progress {
                at: Some(now.into()),
                ..report.progress.clone()
            });
            self.progress_id = Some((attempt_ref.attempt, report.id));
        }
        let state = stop_reason.map_or(AttemptState::Running, |reason| {
            AttemptState::CancelRequested { reason }
        });
        Renewed::Live {
            state,
            progress_due,
            reported,
        }
    }
}

/// What decided a call's final outcome: a responder's winning result, with its response (none for a declared
/// error), or anything else.
enum Decider {
    WinningResult { response: Bytes, size: u64 },
    Other,
}

fn response_of(result: &AttemptResult) -> Bytes {
    match result {
        AttemptResult::Ok { result } => result.clone(),
        AttemptResult::AppError { .. }
        | AttemptResult::Failed { .. }
        | AttemptResult::Cancelled => Bytes::new(),
    }
}

/// How the next attempt after `attempt` is numbered.
fn following(attempt: AttemptNumber) -> AttemptNumber {
    AttemptNumber::try_from(attempt.get().saturating_add(1)).unwrap_or(attempt)
}

/// The outcome of an attempt that ended at its stop grace with no pending outcome to follow, as it is when the
/// attempt had stopped for a retry.
fn stop_grace_outcome(reason: &str) -> Outcome {
    match reason {
        ATTEMPT_TIMEOUT => of_code(OutcomeCode::DeadlineExceeded),
        PROGRESS_TIMEOUT => of_code(OutcomeCode::ResponderFailed),
        _ => of_code(OutcomeCode::Cancelled),
    }
}

#[cfg(test)]
#[path = "stored_call_test.rs"]
mod stored_call_test;
