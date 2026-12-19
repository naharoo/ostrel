use ostrel_backend::BackendError;
use ostrel_backend::types::{
    ExpiryKind, Next, NextError, Resolve, ResolveReason, ResolveTarget, Transition,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, GroupName};
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};
use ostrel_values::Ts;

use super::State;
use super::expiry::call_entry;
use super::outcomes::{DecidedOutcomeError, decided};
use super::stored_call::{AttemptEnd, AttemptStop, Followed, ReselectRefusal};

/// Why the in-memory Backend refuses a resolution before looking at its target.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ResolveError {
    #[error("call {call_id} is not a streaming call, which {reason} resolutions end")]
    NotStreaming {
        reason: &'static str,
        call_id: CallId,
    },
    #[error(
        "the Backend decides a Collect Policy itself, in the step that ends the branch that decides it"
    )]
    CollectIsTheBackends,
    #[error("{reason} resolutions apply to {expected}")]
    WrongTarget {
        reason: &'static str,
        expected: &'static str,
    },
    #[error("{reason} resolutions take {expected}")]
    WrongContinuation {
        reason: &'static str,
        expected: &'static str,
    },
    #[error(
        "a reselection moves the invocation of a unicast call's attempt, and {branch:?} is a branch of a Broadcast"
    )]
    ReselectedBranch { branch: Branch },
    #[error(transparent)]
    Reselection(#[from] ReselectRefusal),
    #[error(transparent)]
    ReselectionTime(#[from] ostrel_backend::types::BeyondTimeRange),
    #[error("a violated stream ends REJECTED or RESPONDER_FAILED, not {code}")]
    NotAViolationOutcome { code: &'static str },
    #[error("a stream interrupted with a detail code names it, and an empty one names nothing")]
    EmptyDetailCode,
    #[error("a queue expiry ends its attempt OVERLOADED or NO_RESPONDERS, not {code}")]
    NotAQueueExpiryOutcome { code: &'static str },
    #[error(transparent)]
    Outcome(#[from] DecidedOutcomeError),
    #[error(transparent)]
    Continuation(#[from] NextError),
}

impl From<ResolveError> for BackendError {
    fn from(error: ResolveError) -> Self {
        match error {
            ResolveError::CollectIsTheBackends
            | ResolveError::NotStreaming { .. }
            | ResolveError::WrongTarget { .. }
            | ResolveError::WrongContinuation { .. }
            | ResolveError::NotAQueueExpiryOutcome { .. }
            | ResolveError::NotAViolationOutcome { .. }
            | ResolveError::EmptyDetailCode
            | ResolveError::ReselectedBranch { .. }
            | ResolveError::Reselection(_)
            | ResolveError::ReselectionTime(_)
            | ResolveError::Outcome(_)
            | ResolveError::Continuation(_) => Self::Invalid {
                detail: error.to_string(),
            },
        }
    }
}

/// A resolution the in-memory Backend applies, with its target and decided outcome parsed.
enum Resolution {
    Deadline(CallId),
    FailCall(CallId, Outcome, Next),
    FailUnclaimed(CallId, AttemptNumber, Outcome, Next),
    FailBranch(CallId, Branch, AttemptNumber, Outcome, Next),
    EndAttempt(AttemptRef, AttemptEnd, Next),
    StopAttempt(AttemptRef, AttemptStop),
    ExpireQueued(AttemptRef, Outcome, Next),
    Reselect(AttemptRef, GroupName, Ts),
    ExpireWait(CallId, Next),
    EndStream(CallId, StreamEnd),
}

/// Why a stream ends, which decides its outcome and the reason its attempts are told to stop for.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum StreamEnd {
    /// No item for the idle timeout of the call's policy.
    Idle,
    /// A node under either side died or drained, or the Session carrying the stream dropped.
    Interrupted { detail_code: Option<String> },
    /// An item broke the stream's policy, which the core ended with this outcome.
    Violated(Outcome),
}

impl StreamEnd {
    fn outcome(&self) -> Outcome {
        match self {
            Self::Idle => Outcome {
                code: OutcomeCode::DeadlineExceeded.into(),
                detail_code: IDLE_TIMEOUT.to_owned(),
                ..Outcome::default()
            },
            Self::Interrupted { detail_code } => Outcome {
                code: OutcomeCode::StreamInterrupted.into(),
                detail_code: detail_code.clone().unwrap_or_default(),
                ..Outcome::default()
            },
            Self::Violated(outcome) => outcome.clone(),
        }
    }

    fn stop_reason(&self) -> &'static str {
        match self {
            Self::Idle => IDLE_TIMEOUT,
            Self::Interrupted { .. } => OutcomeCode::StreamInterrupted.as_str_name(),
            Self::Violated(outcome) => outcome.code().as_str_name(),
        }
    }
}

const IDLE_TIMEOUT: &str = "IDLE_TIMEOUT";

const A_CALL: &str = "a call";
const AN_ATTEMPT: &str = "an attempt";
const FINAL: &str = "Next::Final";
const FINAL_OR_RETRY: &str = "Next::Final or Next::RetryAt";
const ENDING: &str = "Next::Final, Next::RetryAt or Next::Redeliver";
const STOPPING: &str = "Next::Stop or Next::StopAndRetryAt";

impl State {
    pub(crate) fn resolve(
        &mut self,
        resolve: &Resolve,
        now: Ts,
    ) -> Result<Transition, ResolveError> {
        let resolution = parse(resolve)?;
        let call_id = call_of(&resolve.target);
        let before = self.calls.observe(&call_id);
        let effects = match resolution {
            Resolution::Deadline(call_id) => return Ok(self.resolve_deadline(call_id, now)),
            Resolution::EndStream(call_id, end) => {
                return self.resolve_stream_end(call_id, &end, now);
            }
            Resolution::FailCall(call_id, outcome, next) => self
                .calls
                .get_mut(&call_id, now)
                .and_then(|stored| stored.fail(&outcome, &next, now)),
            Resolution::FailUnclaimed(call_id, attempt, outcome, next) => self
                .calls
                .get_mut(&call_id, now)
                .and_then(|stored| stored.fail_unclaimed(attempt, &outcome, &next, now)),
            Resolution::FailBranch(call_id, branch, attempt, outcome, next) => self
                .calls
                .get_mut(&call_id, now)
                .and_then(|stored| stored.fail_branch(&branch, attempt, &outcome, &next, now)),
            Resolution::EndAttempt(attempt_ref, end, next) => self
                .calls
                .get_mut(&attempt_ref.call_id, now)
                .and_then(|stored| stored.end_attempt(&attempt_ref, &end, &next, now)),
            Resolution::StopAttempt(attempt_ref, stop) => self
                .calls
                .get_mut(&attempt_ref.call_id, now)
                .and_then(|stored| stored.stop_attempt(&attempt_ref, &stop, now)),
            Resolution::ExpireQueued(attempt_ref, outcome, next) => self
                .calls
                .get_mut(&attempt_ref.call_id, now)
                .and_then(|stored| stored.expire_queued(&attempt_ref, &outcome, &next, now)),
            Resolution::Reselect(attempt_ref, group, queue_expires_at) => {
                match self.calls.get_mut(&attempt_ref.call_id, now) {
                    Some(stored) => stored.reselect(&attempt_ref, &group, queue_expires_at, now)?,
                    None => None,
                }
            }
            Resolution::ExpireWait(call_id, next) => self
                .calls
                .get_mut(&call_id, now)
                .and_then(|stored| stored.expire_wait(&next, now)),
        };
        Ok(self.apply_transition(call_id, before.as_ref(), effects))
    }
}

impl State {
    /// Ends the stream of a call that has not ended and is not ending already: at once if no attempt is live,
    /// else as the pending outcome while the live attempts stop. An idle end applies only while the call's
    /// `StreamIdle` entry is the one that came due, so an item that moved it after a reaper claimed it keeps the
    /// call going.
    fn resolve_stream_end(
        &mut self,
        call_id: CallId,
        end: &StreamEnd,
        now: Ts,
    ) -> Result<Transition, ResolveError> {
        let reason = match end {
            StreamEnd::Idle => "StreamIdle",
            StreamEnd::Interrupted { .. } => "StreamInterrupted",
            StreamEnd::Violated(_) => "StreamViolated",
        };
        let entry = call_entry(ExpiryKind::StreamIdle, call_id);
        let held = self.expiry.is_due_or_held(&entry, now);
        let Some(stored) = self.calls.get_mut(&call_id, now) else {
            return Ok(Transition::Stale);
        };
        if stored.state().is_terminal() {
            return Ok(Transition::Stale);
        }
        if !stored.is_streaming() {
            return Err(ResolveError::NotStreaming { reason, call_id });
        }
        if stored.is_ending() || (matches!(end, StreamEnd::Idle) && !held) {
            return Ok(Transition::Stale);
        }
        let before = stored.observe();
        let effects = stored.end_stream(&end.outcome(), end.stop_reason(), now);
        self.expiry.remove(&entry);
        Ok(self.apply_transition(call_id, Some(&before), Some(effects)))
    }
}

fn call_of(target: &ResolveTarget) -> CallId {
    match target {
        ResolveTarget::Attempt(attempt_ref) => attempt_ref.call_id,
        ResolveTarget::Branch { call_id, .. }
        | ResolveTarget::Call(call_id)
        | ResolveTarget::Unclaimed { call_id, .. } => *call_id,
    }
}

/// Checks, in order, that the in-memory Backend supports the reason and the target, then that the reason takes
/// this target and continuation.
fn parse(resolve: &Resolve) -> Result<Resolution, ResolveError> {
    resolve.next.check_range()?;
    let reason = applied_reason(&resolve.reason)?;
    let target = match &resolve.target {
        ResolveTarget::Branch {
            call_id,
            branch,
            attempt,
        } => Target::Branch(*call_id, branch.clone(), *attempt),
        ResolveTarget::Attempt(attempt_ref) => Target::Attempt(attempt_ref.clone()),
        ResolveTarget::Call(call_id) => Target::Call(*call_id),
        ResolveTarget::Unclaimed { call_id, attempt } => Target::Unclaimed(*call_id, *attempt),
    };
    reason.resolution(target, &resolve.next)
}

/// The reasons the in-memory Backend applies.
enum Reason {
    AttemptLost,
    AttemptTimedOut,
    ProgressMissed,
    Deadline,
    StopGraceExpired,
    Fail(Outcome),
    QueueExpired(Outcome),
    QueueReselected(GroupName, Ts),
    WaitExpired,
    StreamEnded(StreamEnd),
}

enum Target {
    Attempt(AttemptRef),
    Branch(CallId, Branch, AttemptNumber),
    Call(CallId),
    Unclaimed(CallId, AttemptNumber),
}

fn applied_reason(reason: &ResolveReason) -> Result<Reason, ResolveError> {
    match reason {
        ResolveReason::AttemptLost => Ok(Reason::AttemptLost),
        ResolveReason::AttemptTimedOut => Ok(Reason::AttemptTimedOut),
        ResolveReason::ProgressMissed => Ok(Reason::ProgressMissed),
        ResolveReason::Deadline => Ok(Reason::Deadline),
        ResolveReason::StopGraceExpired => Ok(Reason::StopGraceExpired),
        ResolveReason::Fail { outcome } => Ok(Reason::Fail(outcome.clone())),
        ResolveReason::QueueExpired { outcome } => Ok(Reason::QueueExpired(outcome.clone())),
        ResolveReason::QueueReselected {
            group,
            queue_expires_at,
        } => Ok(Reason::QueueReselected(group.clone(), *queue_expires_at)),
        ResolveReason::WaitExpired => Ok(Reason::WaitExpired),
        ResolveReason::CollectSatisfied => Err(ResolveError::CollectIsTheBackends),
        ResolveReason::StreamInterrupted { detail_code } => {
            if detail_code.as_deref() == Some("") {
                return Err(ResolveError::EmptyDetailCode);
            }
            Ok(Reason::StreamEnded(StreamEnd::Interrupted {
                detail_code: detail_code.clone(),
            }))
        }
        ResolveReason::StreamIdle => Ok(Reason::StreamEnded(StreamEnd::Idle)),
        ResolveReason::StreamViolated { outcome } => {
            let code = decided(outcome)?.code();
            if !matches!(code, OutcomeCode::Rejected | OutcomeCode::ResponderFailed) {
                return Err(ResolveError::NotAViolationOutcome {
                    code: code.as_str_name(),
                });
            }
            Ok(Reason::StreamEnded(StreamEnd::Violated(decided(outcome)?)))
        }
    }
}

impl Reason {
    fn name(&self) -> &'static str {
        match self {
            Self::AttemptLost => "AttemptLost",
            Self::AttemptTimedOut => "AttemptTimedOut",
            Self::ProgressMissed => "ProgressMissed",
            Self::Deadline => "Deadline",
            Self::StopGraceExpired => "StopGraceExpired",
            Self::Fail(_) => "Fail",
            Self::QueueExpired(_) => "QueueExpired",
            Self::QueueReselected(..) => "QueueReselected",
            Self::WaitExpired => "WaitExpired",
            Self::StreamEnded(StreamEnd::Idle) => "StreamIdle",
            Self::StreamEnded(StreamEnd::Interrupted { .. }) => "StreamInterrupted",
            Self::StreamEnded(StreamEnd::Violated(_)) => "StreamViolated",
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one flat table of the reasons and the targets and continuations each takes"
    )]
    fn resolution(self, target: Target, next: &Next) -> Result<Resolution, ResolveError> {
        let reason = self.name();
        let wrong_target = |expected| ResolveError::WrongTarget { reason, expected };
        let wrong_next = |expected| ResolveError::WrongContinuation { reason, expected };
        match (self, target) {
            (Self::Deadline, Target::Call(call_id)) => {
                final_only(next).ok_or_else(|| wrong_next(FINAL))?;
                Ok(Resolution::Deadline(call_id))
            }
            (Self::Fail(outcome), target) => {
                let outcome = decided(&outcome)?;
                Ok(match target {
                    Target::Call(call_id) => {
                        final_or_retry(next).ok_or_else(|| wrong_next(FINAL_OR_RETRY))?;
                        Resolution::FailCall(call_id, outcome, next.clone())
                    }
                    Target::Unclaimed(call_id, attempt) => {
                        final_or_retry(next).ok_or_else(|| wrong_next(FINAL_OR_RETRY))?;
                        Resolution::FailUnclaimed(call_id, attempt, outcome, next.clone())
                    }
                    Target::Branch(call_id, branch, attempt) => {
                        final_or_retry(next).ok_or_else(|| wrong_next(FINAL_OR_RETRY))?;
                        Resolution::FailBranch(call_id, branch, attempt, outcome, next.clone())
                    }
                    Target::Attempt(attempt_ref) => {
                        ending(next).ok_or_else(|| wrong_next(ENDING))?;
                        Resolution::EndAttempt(
                            attempt_ref,
                            AttemptEnd::Failed(outcome),
                            next.clone(),
                        )
                    }
                })
            }
            (Self::AttemptLost, Target::Attempt(attempt_ref)) => {
                ending(next).ok_or_else(|| wrong_next(ENDING))?;
                Ok(Resolution::EndAttempt(
                    attempt_ref,
                    AttemptEnd::Lost,
                    next.clone(),
                ))
            }
            (Self::StopGraceExpired, Target::Attempt(attempt_ref)) => {
                final_only(next).ok_or_else(|| wrong_next(FINAL))?;
                Ok(Resolution::EndAttempt(
                    attempt_ref,
                    AttemptEnd::StopGraceEnded,
                    Next::Final,
                ))
            }
            (Self::AttemptTimedOut, Target::Attempt(attempt_ref)) => {
                let followed = followed(next)?.ok_or_else(|| wrong_next(STOPPING))?;
                Ok(Resolution::StopAttempt(
                    attempt_ref,
                    AttemptStop::TimedOut(followed),
                ))
            }
            (Self::ProgressMissed, Target::Attempt(attempt_ref)) => {
                let followed = followed(next)?.ok_or_else(|| wrong_next(STOPPING))?;
                Ok(Resolution::StopAttempt(
                    attempt_ref,
                    AttemptStop::ProgressMissed(followed),
                ))
            }
            (Self::QueueExpired(outcome), Target::Attempt(attempt_ref)) => {
                final_or_retry(next).ok_or_else(|| wrong_next(FINAL_OR_RETRY))?;
                Ok(Resolution::ExpireQueued(
                    attempt_ref,
                    queue_expiry_outcome(&outcome)?,
                    next.clone(),
                ))
            }
            (Self::QueueReselected(group, queue_expires_at), Target::Attempt(attempt_ref)) => {
                final_only(next).ok_or_else(|| wrong_next(FINAL))?;
                if attempt_ref.branch != Branch::Unicast {
                    return Err(ResolveError::ReselectedBranch {
                        branch: attempt_ref.branch,
                    });
                }
                ostrel_backend::types::check_time_range(queue_expires_at)?;
                Ok(Resolution::Reselect(attempt_ref, group, queue_expires_at))
            }
            (Self::WaitExpired, Target::Call(call_id)) => {
                final_or_retry(next).ok_or_else(|| wrong_next(FINAL_OR_RETRY))?;
                Ok(Resolution::ExpireWait(call_id, next.clone()))
            }
            (Self::StreamEnded(end), Target::Call(call_id)) => {
                final_only(next).ok_or_else(|| wrong_next(FINAL))?;
                Ok(Resolution::EndStream(call_id, end))
            }
            (
                Self::Deadline | Self::WaitExpired | Self::StreamEnded(_),
                Target::Attempt(_) | Target::Branch(..) | Target::Unclaimed(..),
            ) => Err(wrong_target(A_CALL)),
            (
                Self::AttemptLost
                | Self::StopGraceExpired
                | Self::AttemptTimedOut
                | Self::ProgressMissed
                | Self::QueueExpired(_)
                | Self::QueueReselected(..),
                Target::Call(_) | Target::Branch(..) | Target::Unclaimed(..),
            ) => Err(wrong_target(AN_ATTEMPT)),
        }
    }
}

/// The outcome the core decided for an unclaimed invocation: `OVERLOADED` if a group it may go to has live
/// registrations, else `NO_RESPONDERS`.
fn queue_expiry_outcome(outcome: &Outcome) -> Result<Outcome, ResolveError> {
    let outcome = decided(outcome)?;
    match outcome.code() {
        OutcomeCode::Overloaded | OutcomeCode::NoResponders => Ok(outcome),
        code @ (OutcomeCode::Unspecified
        | OutcomeCode::Ok
        | OutcomeCode::Rejected
        | OutcomeCode::Throttled
        | OutcomeCode::Unavailable
        | OutcomeCode::ResponderLost
        | OutcomeCode::ResponderFailed
        | OutcomeCode::AppError
        | OutcomeCode::DeadlineExceeded
        | OutcomeCode::Cancelled
        | OutcomeCode::StreamInterrupted
        | OutcomeCode::Incomplete
        | OutcomeCode::IdempotencyConflict
        | OutcomeCode::ResultExpired
        | OutcomeCode::Internal) => Err(ResolveError::NotAQueueExpiryOutcome {
            code: code.as_str_name(),
        }),
    }
}

fn final_only(next: &Next) -> Option<()> {
    matches!(next, Next::Final).then_some(())
}

/// What follows an attempt that is stopped for a timer, or `None` for a continuation that does not stop it.
fn followed(next: &Next) -> Result<Option<Followed>, ResolveError> {
    match next {
        Next::Stop { pending_outcome } => Ok(Some(Followed::Pending(decided(pending_outcome)?))),
        Next::StopAndRetryAt(at) => Ok(Some(Followed::Retry(*at))),
        Next::Final | Next::RetryAt(_) | Next::Redeliver { .. } => Ok(None),
    }
}

fn final_or_retry(next: &Next) -> Option<()> {
    matches!(next, Next::Final | Next::RetryAt(_)).then_some(())
}

/// A continuation that ends the attempt it follows.
fn ending(next: &Next) -> Option<()> {
    matches!(
        next,
        Next::Final | Next::RetryAt(_) | Next::Redeliver { .. }
    )
    .then_some(())
}

#[cfg(test)]
#[path = "resolution_test.rs"]
mod resolution_test;
