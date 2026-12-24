use ostrel_backend::types::{Next, NextError, Resolve, ResolveReason, ResolveTarget, Transition};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId, GroupName};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use ostrel_values::Ts;
use postgres_types::Type;

use crate::backend::PostgresBackend;
use crate::continuation::Continuation;
use crate::functions::unexpected;
use crate::moved::{detail_of, moved, tag_of};
use crate::outcomes::{DecidedOutcome, DecidedOutcomeError};

/// The stop reasons the Backend gives an attempt it stops by itself; a cancel's reason is the caller's, and a
/// failure's is its outcome code.
const DEADLINE: &str = "DEADLINE";
const ATTEMPT_TIMEOUT: &str = "ATTEMPT_TIMEOUT";
const PROGRESS_TIMEOUT: &str = "PROGRESS_TIMEOUT";
const IDLE_TIMEOUT: &str = "IDLE_TIMEOUT";

/// Why the Postgres Backend refuses a resolution before looking at its target.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ResolveError {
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
            | ResolveError::WrongTarget { .. }
            | ResolveError::WrongContinuation { .. }
            | ResolveError::NotAQueueExpiryOutcome { .. }
            | ResolveError::NotAViolationOutcome { .. }
            | ResolveError::EmptyDetailCode
            | ResolveError::ReselectedBranch { .. }
            | ResolveError::ReselectionTime(_)
            | ResolveError::Outcome(_)
            | ResolveError::Continuation(_) => Self::Invalid {
                detail: error.to_string(),
            },
        }
    }
}

/// A resolution the Postgres Backend applies, with its target and decided outcome parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Resolution {
    Deadline(CallId),
    FailCall(CallId, DecidedOutcome, Continuation),
    FailUnclaimed(CallId, AttemptNumber, DecidedOutcome, Continuation),
    FailBranch(CallId, Branch, AttemptNumber, DecidedOutcome, Continuation),
    AttemptLost(AttemptRef, Continuation),
    StopGraceEnded(AttemptRef),
    FailAttempt(AttemptRef, DecidedOutcome, Continuation),
    AttemptTimedOut(AttemptRef, Followed),
    ProgressMissed(AttemptRef, Followed),
    QueueExpired(AttemptRef, DecidedOutcome, Continuation),
    Reselect(AttemptRef, GroupName, Ts),
    WaitExpired(CallId, Continuation),
    StreamEnded(CallId, StreamEnd, DecidedOutcome),
}

/// Why a stream ends, which decides its outcome and the reason its attempts are told to stop for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamEnd {
    /// No item for the idle timeout of the call's policy.
    Idle,
    /// A node under either side died or drained, or the Session carrying the stream dropped.
    Interrupted,
    /// An item broke the stream's policy, which the core ended with an outcome of this code.
    Violated(OutcomeCode),
}

impl StreamEnd {
    /// The outcome the reason fixes; a violation's is the core's, which the reason carries.
    fn outcome(self) -> Outcome {
        match self {
            Self::Idle => Outcome {
                code: OutcomeCode::DeadlineExceeded.into(),
                detail_code: IDLE_TIMEOUT.to_owned(),
                ..Outcome::default()
            },
            Self::Interrupted => Outcome {
                code: OutcomeCode::StreamInterrupted.into(),
                ..Outcome::default()
            },
            Self::Violated(code) => Outcome {
                code: code.into(),
                ..Outcome::default()
            },
        }
    }

    fn kind(self) -> &'static str {
        match self {
            Self::Idle => "stream_idle",
            Self::Interrupted => "stream_interrupted",
            Self::Violated(_) => "stream_violated",
        }
    }

    fn stop_reason(self) -> &'static str {
        match self {
            Self::Idle => IDLE_TIMEOUT,
            Self::Interrupted => OutcomeCode::StreamInterrupted.as_str_name(),
            Self::Violated(code) => code.as_str_name(),
        }
    }
}

/// What follows an attempt that is stopped for a timer: the call's pending outcome, or the retry that makes the
/// attempt non-current.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Followed {
    Pending(DecidedOutcome),
    Retry(Continuation),
}

impl Followed {
    fn continuation(&self) -> Continuation {
        match self {
            Self::Pending(_) => Continuation::Stop,
            Self::Retry(continuation) => *continuation,
        }
    }

    fn outcome(&self) -> Option<&DecidedOutcome> {
        match self {
            Self::Pending(outcome) => Some(outcome),
            Self::Retry(_) => None,
        }
    }
}

/// A resolution checked against the reasons, targets and continuations the Backend takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Resolving(Resolution);

const A_CALL: &str = "a call";
const AN_ATTEMPT: &str = "an attempt";
const FINAL: &str = "Next::Final";
const FINAL_OR_RETRY: &str = "Next::Final or Next::RetryAt";
const ENDING: &str = "Next::Final, Next::RetryAt or Next::Redeliver";
const STOPPING: &str = "Next::Stop or Next::StopAndRetryAt";

impl Resolving {
    /// Checks, in order, that the Backend supports the reason and the target, then that the reason takes this
    /// target and continuation.
    pub(crate) fn new(resolve: &Resolve) -> Result<Self, ResolveError> {
        let reason = Reason::of(&resolve.reason)?;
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
        reason.resolution(target, &resolve.next).map(Self)
    }

    /// What the resolution is, its call, the branch and number of its attempt (empty for a call), the outcome it
    /// brings as code and details, the execution of an attempt it ends, and the reason it stops attempts for.
    fn params(&self) -> Params {
        let (kind, call_id, attempt) = match &self.0 {
            Resolution::Deadline(call_id) => ("deadline", *call_id, None),
            Resolution::FailCall(call_id, ..) => ("fail_call", *call_id, None),
            Resolution::FailBranch(call_id, ..) => ("fail_branch", *call_id, None),
            Resolution::FailUnclaimed(call_id, ..) => ("fail_unclaimed", *call_id, None),
            Resolution::AttemptLost(attempt, _) => ("attempt_lost", attempt.call_id, Some(attempt)),
            Resolution::StopGraceEnded(attempt) => {
                ("stop_grace_ended", attempt.call_id, Some(attempt))
            }
            Resolution::FailAttempt(attempt, ..) => {
                ("fail_attempt", attempt.call_id, Some(attempt))
            }
            Resolution::AttemptTimedOut(attempt, _) => {
                ("attempt_timed_out", attempt.call_id, Some(attempt))
            }
            Resolution::ProgressMissed(attempt, _) => {
                ("progress_missed", attempt.call_id, Some(attempt))
            }
            Resolution::QueueExpired(attempt, ..) => {
                ("queue_expired", attempt.call_id, Some(attempt))
            }
            Resolution::Reselect(attempt, ..) => ("reselect", attempt.call_id, Some(attempt)),
            Resolution::WaitExpired(call_id, _) => ("wait_expired", *call_id, None),
            Resolution::StreamEnded(call_id, end, _) => (end.kind(), *call_id, None),
        };
        let (branch, number) = match (attempt, &self.0) {
            (Some(attempt), _) => (attempt.branch.to_string(), Some(attempt.attempt)),
            (None, Resolution::FailBranch(_, branch, attempt, ..)) => {
                (branch.to_string(), Some(*attempt))
            }
            (None, Resolution::FailUnclaimed(_, attempt, ..)) => (String::new(), Some(*attempt)),
            (None, _) => (String::new(), None),
        };
        let (code, details) = self.outcome();
        let continuation = self.continuation();
        let (group, queue_expires_at) = match &self.0 {
            Resolution::Reselect(_, group, queue_expires_at) => (
                Some(group.to_string()),
                Some(queue_expires_at.unix_micros()),
            ),
            Resolution::Deadline(_)
            | Resolution::FailCall(..)
            | Resolution::FailUnclaimed(..)
            | Resolution::FailBranch(..)
            | Resolution::AttemptLost(..)
            | Resolution::StopGraceEnded(_)
            | Resolution::FailAttempt(..)
            | Resolution::AttemptTimedOut(..)
            | Resolution::ProgressMissed(..)
            | Resolution::QueueExpired(..)
            | Resolution::WaitExpired(..)
            | Resolution::StreamEnded(..) => (None, None),
        };
        Params {
            kind,
            call_id: call_id.to_string(),
            branch,
            attempt: number.and_then(|number| i32::try_from(number.get()).ok()),
            code: code.map(|code| code.as_str_name()),
            details: details.to_vec(),
            attempt_executed: self
                .attempt_executed()
                .map(|executed| executed.as_str_name()),
            reason: self.stop_reason(),
            upon: continuation.kind(),
            at: continuation.at(),
            span: continuation.span(),
            group,
            queue_expires_at,
        }
    }

    fn continuation(&self) -> Continuation {
        match &self.0 {
            Resolution::Deadline(_)
            | Resolution::StopGraceEnded(_)
            | Resolution::Reselect(..)
            | Resolution::StreamEnded(..) => Continuation::Final,
            Resolution::FailCall(_, _, continuation)
            | Resolution::FailUnclaimed(_, _, _, continuation)
            | Resolution::FailBranch(_, _, _, _, continuation)
            | Resolution::AttemptLost(_, continuation)
            | Resolution::FailAttempt(_, _, continuation)
            | Resolution::QueueExpired(_, _, continuation)
            | Resolution::WaitExpired(_, continuation) => *continuation,
            Resolution::AttemptTimedOut(_, followed) | Resolution::ProgressMissed(_, followed) => {
                followed.continuation()
            }
        }
    }

    fn outcome(&self) -> (Option<OutcomeCode>, &[u8]) {
        match &self.0 {
            Resolution::Deadline(_) => (Some(OutcomeCode::DeadlineExceeded), &[]),
            Resolution::WaitExpired(..) => (Some(OutcomeCode::NoResponders), &[]),
            Resolution::AttemptLost(..) => (Some(OutcomeCode::ResponderLost), &[]),
            Resolution::Reselect(..) | Resolution::StopGraceEnded(_) => (None, &[]),
            Resolution::FailCall(_, outcome, _)
            | Resolution::FailUnclaimed(_, _, outcome, _)
            | Resolution::FailBranch(_, _, _, outcome, _)
            | Resolution::FailAttempt(_, outcome, _)
            | Resolution::QueueExpired(_, outcome, _)
            | Resolution::StreamEnded(_, _, outcome) => (Some(outcome.code()), outcome.details()),
            Resolution::AttemptTimedOut(_, followed) | Resolution::ProgressMissed(_, followed) => {
                followed.outcome().map_or((None, &[]), |outcome| {
                    (Some(outcome.code()), outcome.details())
                })
            }
        }
    }

    /// An attempt that ends without its responder's result may have run its handler or not.
    fn attempt_executed(&self) -> Option<Executed> {
        match &self.0 {
            Resolution::AttemptLost(..)
            | Resolution::StopGraceEnded(_)
            | Resolution::FailAttempt(..) => Some(Executed::Unknown),
            Resolution::Deadline(_)
            | Resolution::FailCall(..)
            | Resolution::FailUnclaimed(..)
            | Resolution::FailBranch(..)
            | Resolution::WaitExpired(..)
            | Resolution::AttemptTimedOut(..)
            | Resolution::ProgressMissed(..)
            | Resolution::QueueExpired(..)
            | Resolution::Reselect(..)
            | Resolution::StreamEnded(..) => None,
        }
    }

    fn stop_reason(&self) -> Option<&'static str> {
        match &self.0 {
            Resolution::Deadline(_) => Some(DEADLINE),
            Resolution::FailCall(_, outcome, _)
            | Resolution::FailUnclaimed(_, _, outcome, _)
            | Resolution::FailBranch(_, _, _, outcome, _) => Some(outcome.code().as_str_name()),
            Resolution::StreamEnded(_, end, _) => Some(end.stop_reason()),
            Resolution::AttemptTimedOut(..) => Some(ATTEMPT_TIMEOUT),
            Resolution::ProgressMissed(..) => Some(PROGRESS_TIMEOUT),
            Resolution::AttemptLost(..)
            | Resolution::StopGraceEnded(_)
            | Resolution::FailAttempt(..)
            | Resolution::QueueExpired(..)
            | Resolution::Reselect(..)
            | Resolution::WaitExpired(..) => None,
        }
    }
}

/// The reasons the Postgres Backend applies.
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
    StreamEnded(StreamEnd, Outcome),
}

enum Target {
    Attempt(AttemptRef),
    Branch(CallId, Branch, AttemptNumber),
    Call(CallId),
    Unclaimed(CallId, AttemptNumber),
}

impl Reason {
    fn of(reason: &ResolveReason) -> Result<Self, ResolveError> {
        match reason {
            ResolveReason::AttemptLost => Ok(Self::AttemptLost),
            ResolveReason::AttemptTimedOut => Ok(Self::AttemptTimedOut),
            ResolveReason::ProgressMissed => Ok(Self::ProgressMissed),
            ResolveReason::Deadline => Ok(Self::Deadline),
            ResolveReason::StopGraceExpired => Ok(Self::StopGraceExpired),
            ResolveReason::Fail { outcome } => Ok(Self::Fail(outcome.clone())),
            ResolveReason::QueueExpired { outcome } => Ok(Self::QueueExpired(outcome.clone())),
            ResolveReason::QueueReselected {
                group,
                queue_expires_at,
            } => Ok(Self::QueueReselected(group.clone(), *queue_expires_at)),
            ResolveReason::WaitExpired => Ok(Self::WaitExpired),
            ResolveReason::CollectSatisfied => Err(ResolveError::CollectIsTheBackends),
            ResolveReason::StreamInterrupted { detail_code } => {
                if detail_code.as_deref() == Some("") {
                    return Err(ResolveError::EmptyDetailCode);
                }
                Ok(Self::StreamEnded(
                    StreamEnd::Interrupted,
                    Outcome {
                        detail_code: detail_code.clone().unwrap_or_default(),
                        ..StreamEnd::Interrupted.outcome()
                    },
                ))
            }
            ResolveReason::StreamIdle => Ok(Self::StreamEnded(
                StreamEnd::Idle,
                StreamEnd::Idle.outcome(),
            )),
            ResolveReason::StreamViolated { outcome } => {
                let code = DecidedOutcome::parse(outcome)?.code();
                if !matches!(code, OutcomeCode::Rejected | OutcomeCode::ResponderFailed) {
                    return Err(ResolveError::NotAViolationOutcome {
                        code: code.as_str_name(),
                    });
                }
                Ok(Self::StreamEnded(
                    StreamEnd::Violated(code),
                    outcome.clone(),
                ))
            }
        }
    }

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
            Self::StreamEnded(StreamEnd::Idle, _) => "StreamIdle",
            Self::StreamEnded(StreamEnd::Interrupted, _) => "StreamInterrupted",
            Self::StreamEnded(StreamEnd::Violated(_), _) => "StreamViolated",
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
        let final_only = || match next {
            Next::Final => Ok(()),
            Next::Stop { .. }
            | Next::RetryAt(_)
            | Next::Redeliver { .. }
            | Next::StopAndRetryAt(_) => Err(wrong_next(FINAL)),
        };
        let continuation = |takes: fn(&Next) -> bool, expected| {
            if takes(next) {
                Ok(Continuation::of(next)?)
            } else {
                Err(wrong_next(expected))
            }
        };
        let followed = || match next {
            Next::Stop { pending_outcome } => {
                Ok(Followed::Pending(DecidedOutcome::parse(pending_outcome)?))
            }
            Next::StopAndRetryAt(_) => Ok(Followed::Retry(Continuation::of(next)?)),
            Next::Final | Next::RetryAt(_) | Next::Redeliver { .. } => Err(wrong_next(STOPPING)),
        };
        match (self, target) {
            (Self::Deadline, Target::Call(call_id)) => {
                final_only()?;
                Ok(Resolution::Deadline(call_id))
            }
            (Self::Fail(outcome), target) => {
                let continuation = match target {
                    Target::Attempt(_) => continuation(ends_attempt, ENDING)?,
                    Target::Call(_) | Target::Unclaimed(..) | Target::Branch(..) => {
                        continuation(takes_final_or_retry, FINAL_OR_RETRY)?
                    }
                };
                let outcome = DecidedOutcome::parse(&outcome)?;
                Ok(match target {
                    Target::Call(call_id) => Resolution::FailCall(call_id, outcome, continuation),
                    Target::Unclaimed(call_id, attempt) => {
                        Resolution::FailUnclaimed(call_id, attempt, outcome, continuation)
                    }
                    Target::Branch(call_id, branch, attempt) => {
                        Resolution::FailBranch(call_id, branch, attempt, outcome, continuation)
                    }
                    Target::Attempt(attempt) => {
                        Resolution::FailAttempt(attempt, outcome, continuation)
                    }
                })
            }
            (Self::AttemptLost, Target::Attempt(attempt)) => Ok(Resolution::AttemptLost(
                attempt,
                continuation(ends_attempt, ENDING)?,
            )),
            (Self::StopGraceExpired, Target::Attempt(attempt)) => {
                final_only()?;
                Ok(Resolution::StopGraceEnded(attempt))
            }
            (Self::AttemptTimedOut, Target::Attempt(attempt)) => {
                Ok(Resolution::AttemptTimedOut(attempt, followed()?))
            }
            (Self::ProgressMissed, Target::Attempt(attempt)) => {
                Ok(Resolution::ProgressMissed(attempt, followed()?))
            }
            (Self::QueueExpired(outcome), Target::Attempt(attempt)) => {
                let continuation = continuation(takes_final_or_retry, FINAL_OR_RETRY)?;
                Ok(Resolution::QueueExpired(
                    attempt,
                    queue_expiry_outcome(&outcome)?,
                    continuation,
                ))
            }
            (Self::QueueReselected(group, queue_expires_at), Target::Attempt(attempt)) => {
                final_only()?;
                if attempt.branch != Branch::Unicast {
                    return Err(ResolveError::ReselectedBranch {
                        branch: attempt.branch,
                    });
                }
                ostrel_backend::types::check_time_range(queue_expires_at)?;
                Ok(Resolution::Reselect(attempt, group, queue_expires_at))
            }
            (Self::WaitExpired, Target::Call(call_id)) => Ok(Resolution::WaitExpired(
                call_id,
                continuation(takes_final_or_retry, FINAL_OR_RETRY)?,
            )),
            (Self::StreamEnded(end, outcome), Target::Call(call_id)) => {
                final_only()?;
                Ok(Resolution::StreamEnded(
                    call_id,
                    end,
                    DecidedOutcome::parse(&outcome)?,
                ))
            }
            (
                Self::Deadline | Self::WaitExpired | Self::StreamEnded(..),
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

fn takes_final_or_retry(next: &Next) -> bool {
    matches!(next, Next::Final | Next::RetryAt(_))
}

/// A continuation that ends the attempt it follows.
fn ends_attempt(next: &Next) -> bool {
    matches!(
        next,
        Next::Final | Next::RetryAt(_) | Next::Redeliver { .. }
    )
}

/// The core decides a queue expiry's outcome from the call's membership: `OVERLOADED` or `NO_RESPONDERS`.
fn queue_expiry_outcome(outcome: &Outcome) -> Result<DecidedOutcome, ResolveError> {
    let outcome = DecidedOutcome::parse(outcome)?;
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

/// The parameters of `resolve_call`.
struct Params {
    kind: &'static str,
    call_id: String,
    branch: String,
    attempt: Option<i32>,
    code: Option<&'static str>,
    details: Vec<u8>,
    attempt_executed: Option<&'static str>,
    reason: Option<&'static str>,
    upon: &'static str,
    at: Option<i64>,
    span: String,
    group: Option<String>,
    queue_expires_at: Option<i64>,
}

impl PostgresBackend {
    pub(crate) async fn resolve_call(&self, resolve: &Resolve) -> Result<Transition> {
        let function = "resolve_call";
        let params = Resolving::new(resolve)?.params();
        let rows = self
            .mutate(
                function,
                &[
                    (&params.kind, Type::TEXT),
                    (&params.call_id, Type::TEXT),
                    (&params.branch, Type::TEXT),
                    (&params.attempt, Type::INT4),
                    (&params.code, Type::TEXT),
                    (&params.details, Type::BYTEA),
                    (&params.attempt_executed, Type::TEXT),
                    (&params.reason, Type::TEXT),
                    (&params.upon, Type::TEXT),
                    (&params.at, Type::INT8),
                    (&params.span, Type::TEXT),
                    (&params.group, Type::TEXT),
                    (&params.queue_expires_at, Type::INT8),
                ],
            )
            .await?;
        match tag_of(&rows, function)?.as_str() {
            "applied" => Ok(Transition::Applied(moved(&rows, function)?)),
            "stale" => Ok(Transition::Stale),
            "invalid" => Err(BackendError::Invalid {
                detail: detail_of(&rows, function)?,
            }),
            _ => Err(unexpected(function, "a known outcome")),
        }
    }
}

#[cfg(test)]
#[path = "resolution_test.rs"]
mod resolution_test;
