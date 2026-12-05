use ostrel_backend::types::{Next, Resolve, ResolveReason, ResolveTarget, Transition};
use ostrel_backend::{BackendError, Result};
use ostrel_proto::identifiers::{AttemptRef, CallId};
use ostrel_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use redis::Value;

use crate::error::{RedisBackendError, UnsupportedFeature};
use crate::moved::moved;
use crate::outcomes::{DecidedOutcome, DecidedOutcomeError};
use crate::reply::Fields;
use crate::scripts::{ScriptArgs, ScriptName};

/// The stop reasons the Backend gives an attempt it stops by itself; a cancel's reason is the caller's, and a
/// failure's is its outcome code.
const DEADLINE: &str = "DEADLINE";
const ATTEMPT_TIMEOUT: &str = "ATTEMPT_TIMEOUT";
const PROGRESS_TIMEOUT: &str = "PROGRESS_TIMEOUT";

/// Why the Redis Backend refuses a resolution before looking at its target.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ResolveError {
    #[error("resolving needs {feature}, which the Redis backend does not support yet")]
    Unsupported { feature: UnsupportedFeature },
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
    #[error("a queue expiry ends its attempt OVERLOADED or NO_RESPONDERS, not {code}")]
    NotAQueueExpiryOutcome { code: &'static str },
    #[error(transparent)]
    Outcome(#[from] DecidedOutcomeError),
}

impl From<ResolveError> for BackendError {
    fn from(error: ResolveError) -> Self {
        match error {
            ResolveError::Unsupported { feature } => {
                RedisBackendError::Unsupported { feature }.into()
            }
            ResolveError::WrongTarget { .. }
            | ResolveError::WrongContinuation { .. }
            | ResolveError::NotAQueueExpiryOutcome { .. }
            | ResolveError::Outcome(_) => Self::Invalid {
                detail: error.to_string(),
            },
        }
    }
}

/// A resolution the Redis Backend applies, with its target and decided outcome parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Resolution {
    Deadline(CallId),
    FailCall(CallId, DecidedOutcome),
    AttemptLost(AttemptRef),
    StopGraceEnded(AttemptRef),
    FailAttempt(AttemptRef, DecidedOutcome),
    AttemptTimedOut(AttemptRef, DecidedOutcome),
    ProgressMissed(AttemptRef, DecidedOutcome),
    QueueExpired(AttemptRef, DecidedOutcome),
    WaitExpired(CallId),
}

/// A resolution checked against the reasons, targets and continuations the Backend takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Resolving(Resolution);

const A_CALL: &str = "a call";
const AN_ATTEMPT: &str = "an attempt";
const FINAL: &str = "Next::Final";
const STOP: &str = "Next::Stop";

impl Resolving {
    /// Checks, in order, that the Backend supports the reason, the continuation and the target, then that the
    /// reason takes this target and continuation.
    pub(crate) fn new(resolve: &Resolve) -> Result<Self, ResolveError> {
        let reason = Reason::of(&resolve.reason)?;
        check_supported_next(&resolve.next)?;
        let target = match &resolve.target {
            ResolveTarget::Branch { .. } => {
                return Err(ResolveError::Unsupported {
                    feature: UnsupportedFeature::Broadcast,
                });
            }
            ResolveTarget::Attempt(attempt_ref) => Target::Attempt(attempt_ref.clone()),
            ResolveTarget::Call(call_id) => Target::Call(*call_id),
        };
        reason.resolution(target, &resolve.next).map(Self)
    }

    /// What the resolution is, its call, the branch and number of its attempt (empty for a call), the outcome it
    /// brings as code, details and the execution of an attempt it ends, and the reason it stops attempts for.
    pub(crate) fn args(&self) -> ScriptArgs {
        let (kind, call_id, attempt) = match &self.0 {
            Resolution::Deadline(call_id) => ("deadline", *call_id, None),
            Resolution::FailCall(call_id, _) => ("fail_call", *call_id, None),
            Resolution::AttemptLost(attempt) => ("attempt_lost", attempt.call_id, Some(attempt)),
            Resolution::StopGraceEnded(attempt) => {
                ("stop_grace_ended", attempt.call_id, Some(attempt))
            }
            Resolution::FailAttempt(attempt, _) => ("fail_attempt", attempt.call_id, Some(attempt)),
            Resolution::AttemptTimedOut(attempt, _) => {
                ("attempt_timed_out", attempt.call_id, Some(attempt))
            }
            Resolution::ProgressMissed(attempt, _) => {
                ("progress_missed", attempt.call_id, Some(attempt))
            }
            Resolution::QueueExpired(attempt, _) => {
                ("queue_expired", attempt.call_id, Some(attempt))
            }
            Resolution::WaitExpired(call_id) => ("wait_expired", *call_id, None),
        };
        let args = ScriptArgs::new().text(kind).text(call_id);
        let args = match attempt {
            Some(attempt) => args.text(&attempt.branch).text(attempt.attempt),
            None => args.text("").text(""),
        };
        let (code, details) = self.outcome();
        args.text(code.map_or("", |code| code.as_str_name()))
            .bytes(details)
            .text(
                self.attempt_executed()
                    .map_or("", |executed| executed.as_str_name()),
            )
            .text(self.stop_reason().unwrap_or(""))
    }

    fn call_id(&self) -> CallId {
        match &self.0 {
            Resolution::Deadline(call_id)
            | Resolution::FailCall(call_id, _)
            | Resolution::WaitExpired(call_id) => *call_id,
            Resolution::AttemptLost(attempt)
            | Resolution::StopGraceEnded(attempt)
            | Resolution::FailAttempt(attempt, _)
            | Resolution::AttemptTimedOut(attempt, _)
            | Resolution::ProgressMissed(attempt, _)
            | Resolution::QueueExpired(attempt, _) => attempt.call_id,
        }
    }

    /// Reads the `resolve` script's reply: `applied` with what it moved, or `stale`.
    pub(crate) fn transition(&self, reply: Value) -> Result<Transition> {
        let mut reply = Fields::new(ScriptName::Resolve, reply)?;
        let tag = reply.text()?;
        let transition = match tag.as_str() {
            "applied" => Transition::Applied(moved(&mut reply, self.call_id())?),
            "stale" => Transition::Stale,
            _ => return Err(reply.unknown_tag(&tag)),
        };
        reply.finish()?;
        Ok(transition)
    }

    /// The code and details of the outcome the resolution brings; a stop grace's is the pending outcome.
    fn outcome(&self) -> (Option<OutcomeCode>, &[u8]) {
        match &self.0 {
            Resolution::Deadline(_) => (Some(OutcomeCode::DeadlineExceeded), &[]),
            Resolution::WaitExpired(_) => (Some(OutcomeCode::NoResponders), &[]),
            Resolution::AttemptLost(_) => (Some(OutcomeCode::ResponderLost), &[]),
            Resolution::StopGraceEnded(_) => (None, &[]),
            Resolution::FailCall(_, outcome)
            | Resolution::FailAttempt(_, outcome)
            | Resolution::AttemptTimedOut(_, outcome)
            | Resolution::ProgressMissed(_, outcome)
            | Resolution::QueueExpired(_, outcome) => (Some(outcome.code()), outcome.details()),
        }
    }

    /// An attempt that ends without its responder's result may have run its handler or not.
    fn attempt_executed(&self) -> Option<Executed> {
        match &self.0 {
            Resolution::AttemptLost(_)
            | Resolution::StopGraceEnded(_)
            | Resolution::FailAttempt(..) => Some(Executed::Unknown),
            Resolution::Deadline(_)
            | Resolution::FailCall(..)
            | Resolution::WaitExpired(_)
            | Resolution::AttemptTimedOut(..)
            | Resolution::ProgressMissed(..)
            | Resolution::QueueExpired(..) => None,
        }
    }

    fn stop_reason(&self) -> Option<&'static str> {
        match &self.0 {
            Resolution::Deadline(_) => Some(DEADLINE),
            Resolution::FailCall(_, outcome) => Some(outcome.code().as_str_name()),
            Resolution::AttemptTimedOut(..) => Some(ATTEMPT_TIMEOUT),
            Resolution::ProgressMissed(..) => Some(PROGRESS_TIMEOUT),
            Resolution::AttemptLost(_)
            | Resolution::StopGraceEnded(_)
            | Resolution::FailAttempt(..)
            | Resolution::QueueExpired(..)
            | Resolution::WaitExpired(_) => None,
        }
    }
}

/// The reasons the Redis Backend applies.
enum Reason {
    AttemptLost,
    AttemptTimedOut,
    ProgressMissed,
    Deadline,
    StopGraceExpired,
    Fail(Outcome),
    QueueExpired(Outcome),
    WaitExpired,
}

enum Target {
    Attempt(AttemptRef),
    Call(CallId),
}

fn check_supported_next(next: &Next) -> Result<(), ResolveError> {
    match next {
        Next::Final | Next::Stop { .. } => Ok(()),
        Next::RetryAt(_) | Next::Redeliver { .. } | Next::StopAndRetryAt(_) => {
            Err(ResolveError::Unsupported {
                feature: UnsupportedFeature::Retries,
            })
        }
    }
}

impl Reason {
    fn of(reason: &ResolveReason) -> Result<Self, ResolveError> {
        let unsupported = |feature| Err(ResolveError::Unsupported { feature });
        match reason {
            ResolveReason::AttemptLost => Ok(Self::AttemptLost),
            ResolveReason::AttemptTimedOut => Ok(Self::AttemptTimedOut),
            ResolveReason::ProgressMissed => Ok(Self::ProgressMissed),
            ResolveReason::Deadline => Ok(Self::Deadline),
            ResolveReason::StopGraceExpired => Ok(Self::StopGraceExpired),
            ResolveReason::Fail { outcome } => Ok(Self::Fail(outcome.clone())),
            ResolveReason::QueueExpired { outcome } => Ok(Self::QueueExpired(outcome.clone())),
            ResolveReason::WaitExpired => Ok(Self::WaitExpired),
            ResolveReason::CollectSatisfied => unsupported(UnsupportedFeature::Broadcast),
            ResolveReason::StreamInterrupted | ResolveReason::StreamIdle => {
                unsupported(UnsupportedFeature::Streams)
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
            Self::WaitExpired => "WaitExpired",
        }
    }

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
        let pending = || match next {
            Next::Stop { pending_outcome } => Ok(DecidedOutcome::parse(pending_outcome)?),
            Next::Final | Next::RetryAt(_) | Next::Redeliver { .. } | Next::StopAndRetryAt(_) => {
                Err(wrong_next(STOP))
            }
        };
        match (self, target) {
            (Self::Deadline, Target::Call(call_id)) => {
                final_only()?;
                Ok(Resolution::Deadline(call_id))
            }
            (Self::Fail(outcome), target) => {
                final_only()?;
                let outcome = DecidedOutcome::parse(&outcome)?;
                Ok(match target {
                    Target::Call(call_id) => Resolution::FailCall(call_id, outcome),
                    Target::Attempt(attempt) => Resolution::FailAttempt(attempt, outcome),
                })
            }
            (Self::AttemptLost, Target::Attempt(attempt)) => {
                final_only()?;
                Ok(Resolution::AttemptLost(attempt))
            }
            (Self::StopGraceExpired, Target::Attempt(attempt)) => {
                final_only()?;
                Ok(Resolution::StopGraceEnded(attempt))
            }
            (Self::AttemptTimedOut, Target::Attempt(attempt)) => {
                Ok(Resolution::AttemptTimedOut(attempt, pending()?))
            }
            (Self::ProgressMissed, Target::Attempt(attempt)) => {
                Ok(Resolution::ProgressMissed(attempt, pending()?))
            }
            (Self::QueueExpired(outcome), Target::Attempt(attempt)) => {
                final_only()?;
                Ok(Resolution::QueueExpired(
                    attempt,
                    queue_expiry_outcome(&outcome)?,
                ))
            }
            (Self::WaitExpired, Target::Call(call_id)) => {
                final_only()?;
                Ok(Resolution::WaitExpired(call_id))
            }
            (Self::Deadline | Self::WaitExpired, Target::Attempt(_)) => Err(wrong_target(A_CALL)),
            (
                Self::AttemptLost
                | Self::StopGraceExpired
                | Self::AttemptTimedOut
                | Self::ProgressMissed
                | Self::QueueExpired(_),
                Target::Call(_),
            ) => Err(wrong_target(AN_ATTEMPT)),
        }
    }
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

#[cfg(test)]
#[path = "resolution_test.rs"]
mod resolution_test;
