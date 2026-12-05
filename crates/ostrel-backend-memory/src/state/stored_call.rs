use bytes::Bytes;
use ostrel_backend::types::{
    AttemptMove, AttemptPhase, AttemptRecord, AttemptResult, AttemptState, BranchRecord, CallMove,
    CallRecord, CallState, CallSummary, CancelMark, CancelResult, Completion, DedupRef, Made,
    Moved, NewCall, RecordEffect, SessionId, StoppingMark, StoredResult,
};
use ostrel_proto::identifiers::{AttemptNumber, AttemptRef, Branch, GroupName, NodeId, Ts};
use ostrel_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode, Progress};

use super::call_effects::{CallEffects, CancelNotice, StoppedAttempt};
use super::call_snapshot::CallSnapshot;
use super::calls::attempts_made;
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

/// A unicast call with its one branch and the attempts claimed of it, and the rules of first-wins, attempt
/// currency, stopping and pending outcomes applied to them. Without retries and redelivery a call has at most
/// one live attempt, so whenever an attempt ends, the call completes.
#[derive(Debug)]
pub(crate) struct StoredCall {
    admitted: NewCall,
    snapshot: CallSnapshot,
    /// The call's record without its state, outcome and branches, which `branch` holds.
    record: CallRecord,
    /// The branch's record without its attempts.
    branch: BranchRecord,
    attempts: Vec<StoredAttempt>,
    /// The pending outcome came from an attempt or progress timeout, so an explicit cancel replaces it.
    pending_yields_to_cancel: bool,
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

/// The queue of the group a queued invocation waits in, and when its queue expiry comes.
#[derive(Debug, Clone)]
struct QueuePlace {
    group: GroupName,
    expires_at: Ts,
}

#[derive(Debug)]
struct StoredAttempt {
    record: AttemptRecord,
    /// When the progress interval runs from: the claim, or the latest progress report.
    progress_from: Ts,
    /// The result accepted from the attempt and whether it made the call final, for an exact replay.
    accepted: Option<(AttemptResult, bool)>,
}

/// Where a call and its attempts were before a transition, to tell what the transition moved.
#[derive(Debug, Clone)]
pub(crate) struct Observed {
    state: CallState,
    phases: Vec<AttemptPhase>,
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
    fn standing(&self, attempt: AttemptRef) -> AttemptMove {
        let phase = self.phase();
        self.moved_from(attempt, phase)
    }

    fn moved_from(&self, attempt: AttemptRef, left: AttemptPhase) -> AttemptMove {
        let entered = self.phase();
        AttemptMove {
            attempt,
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

/// Whether an explicit cancel replaces a pending outcome: only one of an attempt or progress timeout, which no
/// party has been told yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingKind {
    Firm,
    YieldsToCancel,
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

/// A timer of a running attempt that ran out, with the pending outcome the core decided for it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum AttemptStop {
    TimedOut(Outcome),
    ProgressMissed(Outcome),
}

/// A heartbeat of an attempt, with the progress report it carries.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Renewal {
    pub(crate) session_id: SessionId,
    pub(crate) node_id: NodeId,
    pub(crate) lease_expires_at: Ts,
    pub(crate) report: Option<Progress>,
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
    pub(crate) fn new(admitted: NewCall, snapshot: CallSnapshot, now: Ts) -> Self {
        let record = CallRecord {
            init: admitted.record.clone(),
            dedup: admitted.dedup.map(|spec| DedupRef {
                scope_hash: spec.scope_hash,
                key_hash: spec.key_hash,
            }),
            admitted_at: now,
            deadline: admitted.deadline,
            wait_until: None,
            state: CallState::Admitted,
            cancel: None,
            collect: None,
            branches: Vec::new(),
            decided_outcome: None,
            progress: None,
            outcome: None,
            expires_at: None,
        };
        let branch = BranchRecord {
            branch: Branch::Unicast,
            state: CallState::Admitted,
            current_attempt: AttemptNumber::FIRST,
            retries: 0,
            redeliveries: 0,
            pending_outcome: None,
            outcome: None,
            attempts: Vec::new(),
        };
        Self {
            admitted,
            snapshot,
            record,
            branch,
            attempts: Vec::new(),
            pending_yields_to_cancel: false,
            deadline_applied: false,
            queued_in: None,
            waiting: None,
            result: None,
            completed_at: None,
            result_size: 0,
        }
    }

    pub(crate) fn admitted(&self) -> &NewCall {
        &self.admitted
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
            deadline: self.admitted.deadline,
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
                ..self.branch.clone()
            }],
            ..self.record.clone()
        }
    }

    pub(crate) fn observe(&self) -> Observed {
        Observed {
            state: self.branch.state,
            phases: self.attempts.iter().map(StoredAttempt::phase).collect(),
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
                attempt.moved_from(self.attempt_ref(attempt.record.attempt), *left)
            })
            .collect();
        Moved {
            made: Made::New,
            call: CallMove {
                left: before.state,
                entered: self.branch.state,
                outcome: self.branch.outcome.clone(),
            },
            attempts,
        }
    }

    /// What a request reports that found its transition made already: the call and the attempts chosen by
    /// `involved` stand where they are.
    fn replayed(&self, involved: impl Fn(&StoredAttempt) -> bool) -> Moved {
        Moved {
            made: Made::Replay,
            call: CallMove {
                left: self.branch.state,
                entered: self.branch.state,
                outcome: self.branch.outcome.clone(),
            },
            attempts: self
                .attempts
                .iter()
                .filter(|attempt| involved(attempt))
                .map(|attempt| attempt.standing(self.attempt_ref(attempt.record.attempt)))
                .collect(),
        }
    }

    pub(crate) fn current_attempt(&self) -> AttemptRef {
        self.attempt_ref(self.branch.current_attempt)
    }

    fn attempt_ref(&self, attempt: AttemptNumber) -> AttemptRef {
        AttemptRef {
            call_id: self.admitted.call_id,
            branch: Branch::Unicast,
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

    /// Queues the call's invocation at `attempt` in `group`'s queue until `expires_at`.
    pub(crate) fn queue(
        &mut self,
        attempt: AttemptNumber,
        group: GroupName,
        expires_at: Ts,
    ) -> QueuedInvocation {
        self.waiting = None;
        self.branch.current_attempt = attempt;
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

    /// Completes the waiting call `NO_RESPONDERS` once its wait has ended, unless the deadline has come, which
    /// then decides; `None` if the call does not wait or either time says otherwise.
    pub(crate) fn expire_wait(&mut self, now: Ts) -> Option<CallEffects> {
        let place = self
            .waiting
            .filter(|_| self.branch.state == CallState::Waiting)?;
        (place.until <= now && now < self.admitted.deadline).then_some(())?;
        Some(
            self.complete_unclaimed(&of_code(OutcomeCode::NoResponders), now)
                .1,
        )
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

    /// Completes a call none of whose attempts was claimed with `source`, deleting the invocation it queued.
    pub(crate) fn complete_unclaimed(
        &mut self,
        source: &Outcome,
        now: Ts,
    ) -> (Outcome, CallEffects) {
        let dequeued = self.queued_in.take().map(|place| QueuedInvocation {
            op: self.admitted.op.clone(),
            group: place.group,
            attempt_ref: self.current_attempt(),
        });
        let outcome = self.complete(source, Decider::Other, now);
        let effects = CallEffects {
            dequeued,
            changed: Some(CallState::Completed),
            ..CallEffects::default()
        };
        (outcome, effects)
    }

    /// Completes the call queued at `attempt_ref` with the core's `OVERLOADED` or `NO_RESPONDERS` once its queue
    /// expiry has come, unless the deadline has, which then decides; `None` if the attempt is not the queued one
    /// or either time says otherwise.
    pub(crate) fn expire_queued(
        &mut self,
        attempt_ref: &AttemptRef,
        source: &Outcome,
        now: Ts,
    ) -> Option<CallEffects> {
        let place = self
            .queued_in
            .as_ref()
            .filter(|_| self.branch.state == CallState::Queued)
            .filter(|_| *attempt_ref == self.current_attempt())?;
        (place.expires_at <= now && now < self.admitted.deadline).then_some(())?;
        Some(self.complete_unclaimed(source, now).1)
    }

    /// Makes `source` the call's final outcome, with what only the Backend knows filled in, keeps it as the
    /// call's result with the winning response, if any, and starts the call's result retention.
    fn complete(&mut self, source: &Outcome, decider: Decider, now: Ts) -> Outcome {
        let (won, response, size) = match decider {
            Decider::WinningResult { response, size } => (true, response, size),
            Decider::Other => (false, Bytes::new(), 0),
        };
        let outcome = self.call_outcome(source, won);
        self.branch.state = CallState::Completed;
        self.branch.pending_outcome = None;
        self.branch.outcome = Some(outcome.clone());
        self.completed_at = Some(now);
        self.result_size = size;
        self.record.expires_at = self.expiry_after_completion(now);
        self.result = Some(StoredResult {
            outcome: Some(outcome.clone()),
            payload: response.to_vec(),
            branches: Vec::new(),
        });
        outcome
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
        let attempts = attempts_made(self.branch.state, self.branch.current_attempt);
        for_call(source, self.admitted.call_id, attempts, executed)
    }

    /// Records a responder's result under first-wins. A result that does not win ends its attempt, and the call
    /// with the pending outcome if it has one, else with the result's.
    pub(crate) fn complete_result(
        &mut self,
        attempt_ref: &AttemptRef,
        reported: ReportedResult,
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
            .filter(|(accepted, _)| accepted == reported.result())
            .map(|(_, is_final)| *is_final);
        if let Some(is_final) = replayed {
            let moved = self.replayed(|attempt| attempt.record.attempt == attempt_ref.attempt);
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
        let decider = if wins {
            Decider::WinningResult {
                response: response_of(&result),
                size: result.size(),
            }
        } else {
            Decider::Other
        };
        attempt.accepted = Some((result, true));
        attempt.end(outcome.clone(), now);
        let decisive = match (&self.branch.pending_outcome, wins) {
            (Some(pending), false) => pending.clone(),
            (Some(_) | None, true) | (None, false) => outcome,
        };
        self.complete(&decisive, decider, now);
        let completion = Completion::Accepted {
            is_final: true,
            moved: self.moved_since(&before),
        };
        (completion, ended(attempt_ref))
    }

    fn attempt_index(&self, attempt_ref: &AttemptRef) -> Option<usize> {
        if attempt_ref.branch != Branch::Unicast {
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

    /// Ends a live attempt without its responder's result, completing the call with the pending outcome if it
    /// has one; `None` while Backend time says the end has not come.
    pub(crate) fn end_attempt(
        &mut self,
        attempt_ref: &AttemptRef,
        end: &AttemptEnd,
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
                let since = attempt.record.stopping.as_ref()?.since;
                (now >= due_after(since, stop_grace?)?).then_some(())?;
                pending.clone()?
            }
            AttemptEnd::Failed(outcome) => outcome.clone(),
        };
        attempt.end(for_attempt(&outcome, Executed::Unknown), now);
        self.complete(&pending.unwrap_or(outcome), Decider::Other, now);
        Some(ended(attempt_ref))
    }

    /// Stops a live attempt whose timer ran out, giving the call the core's pending outcome unless it has one;
    /// `None` while Backend time says the timer has not run out, or if the attempt is already stopping.
    pub(crate) fn stop_attempt(
        &mut self,
        attempt_ref: &AttemptRef,
        stop: &AttemptStop,
        now: Ts,
    ) -> Option<CallEffects> {
        let attempt = self
            .live_attempt_mut(attempt_ref)
            .filter(|attempt| attempt.record.stopping.is_none())?;
        let (runs_from, timer, reason, pending) = match stop {
            AttemptStop::TimedOut(pending) => (
                attempt.record.claimed_at,
                self.snapshot.attempt_timeout,
                ATTEMPT_TIMEOUT,
                pending,
            ),
            AttemptStop::ProgressMissed(pending) => (
                attempt.progress_from,
                self.snapshot.progress_interval,
                PROGRESS_TIMEOUT,
                pending,
            ),
        };
        (now >= due_after(runs_from, timer?)?).then_some(())?;
        self.offer_pending(pending, PendingKind::YieldsToCancel);
        Some(self.stop_live_attempts(reason, now))
    }

    /// Stops the running call at its deadline; `None` once it was applied.
    pub(crate) fn stop_at_deadline(&mut self, now: Ts) -> Option<CallEffects> {
        if self.deadline_applied {
            return None;
        }
        self.deadline_applied = true;
        self.offer_pending(&of_code(OutcomeCode::DeadlineExceeded), PendingKind::Firm);
        Some(CallEffects {
            deadline_handled: true,
            ..self.stop_live_attempts(DEADLINE, now)
        })
    }

    /// Ends the call with the core's outcome: at once if no attempt is live, else as its pending outcome while
    /// its attempts stop. `None` for a completed call.
    pub(crate) fn fail(&mut self, source: &Outcome, now: Ts) -> Option<CallEffects> {
        if self.branch.outcome.is_some() {
            return None;
        }
        match self.branch.state {
            CallState::Running => {
                self.offer_pending(source, PendingKind::Firm);
                Some(self.stop_live_attempts(source.code().as_str_name(), now))
            }
            CallState::Admitted
            | CallState::Waiting
            | CallState::Queued
            | CallState::Backoff
            | CallState::Completed => Some(self.complete_unclaimed(source, now).1),
        }
    }

    /// A call none of whose attempts was claimed completes `CANCELLED`; a running call keeps running with
    /// `CANCELLED` pending while its attempts stop. Cancelling a finished call, or a running one again, changes
    /// nothing.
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
        match self.branch.state {
            CallState::Running => {
                if self.record.cancel.is_some() {
                    let moved = self.replayed(StoredAttempt::is_live);
                    return (
                        CancelResult::Stopping { call_id, moved },
                        CallEffects::default(),
                    );
                }
                let reason = mark.reason.clone();
                self.record.cancel = Some(mark);
                if self.pending_yields_to_cancel {
                    self.branch.pending_outcome = None;
                }
                self.offer_pending(&of_code(OutcomeCode::Cancelled), PendingKind::Firm);
                let effects = self.stop_live_attempts(&reason, now);
                let moved = self.moved_since(&before);
                (CancelResult::Stopping { call_id, moved }, effects)
            }
            CallState::Admitted
            | CallState::Waiting
            | CallState::Queued
            | CallState::Backoff
            | CallState::Completed => {
                self.record.cancel = Some(mark);
                let (outcome, effects) =
                    self.complete_unclaimed(&of_code(OutcomeCode::Cancelled), now);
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
        }
    }

    /// The first pending outcome wins: `source` becomes the pending outcome only if there is none.
    fn offer_pending(&mut self, source: &Outcome, kind: PendingKind) {
        if self.branch.pending_outcome.is_none() {
            self.branch.pending_outcome = Some(self.call_outcome(source, false));
            self.pending_yields_to_cancel = kind == PendingKind::YieldsToCancel;
        }
    }

    /// Marks every live attempt stopping for `reason`, or gives an attempt already stopping the later reason,
    /// and sends each a cancel.
    fn stop_live_attempts(&mut self, reason: &str, now: Ts) -> CallEffects {
        let call_id = self.admitted.call_id;
        let stop_grace_due = self
            .snapshot
            .stop_grace
            .and_then(|stop_grace| due_after(now, stop_grace));
        let mut effects = CallEffects {
            changed: Some(CallState::Running),
            ..CallEffects::default()
        };
        for attempt in self.attempts.iter_mut().filter(|attempt| attempt.is_live()) {
            let attempt_ref = AttemptRef {
                call_id,
                branch: Branch::Unicast,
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
        effects
    }

    /// Renews a live attempt's lease and moves it to the reporting Session and node, recording the progress
    /// report it carries. An attempt whose lease has ended by Backend time is gone, though nothing ended it yet.
    pub(crate) fn renew(
        &mut self,
        attempt_ref: &AttemptRef,
        renewal: &Renewal,
        now: Ts,
    ) -> Renewed {
        let progress_interval = self.snapshot.progress_interval;
        let Some(attempt) = self
            .live_attempt_mut(attempt_ref)
            .filter(|attempt| attempt.record.lease_expires_at > now)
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
        let reported = renewal.report.is_some();
        if reported {
            attempt.progress_from = now;
        }
        let progress_due = progress_interval
            .filter(|_| reported && stop_reason.is_none())
            .and_then(|interval| due_after(now, interval));
        if let Some(report) = &renewal.report {
            self.record.progress = Some(report.clone());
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

/// The effects of ending an attempt, which completes its call.
fn ended(attempt_ref: &AttemptRef) -> CallEffects {
    CallEffects {
        ended: vec![attempt_ref.clone()],
        changed: Some(CallState::Completed),
        ..CallEffects::default()
    }
}

#[cfg(test)]
#[path = "stored_call_test.rs"]
mod stored_call_test;
