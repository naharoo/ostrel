//! How the Backend records outcomes: what a responder's result makes of its attempt, which outcomes the core may
//! decide, and the parts of an outcome only the Backend knows (the call id, the attempts made, whether the call
//! executed).

use ostrel_backend::types::{AppErrorBlobError, AttemptResult};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{AppError, Executed, Outcome, OutcomeCode};

/// The detail code of a `Cancelled` result for an attempt nobody asked to stop.
const UNREQUESTED_CANCEL: &str = "UNREQUESTED_CANCEL";

/// What a responder's result makes of its attempt.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ResultOutcome {
    /// The attempt's outcome.
    pub(crate) outcome: Outcome,
    /// Whether the result is final for the call whatever else is pending: an OK or a non-retryable declared
    /// error.
    pub(crate) wins: bool,
}

/// A responder's result with its declared error read from its blob, parsed once before it is applied.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ReportedResult {
    result: AttemptResult,
    app_error: Option<AppError>,
}

impl ReportedResult {
    pub(crate) fn parse(result: AttemptResult) -> Result<Self, AppErrorBlobError> {
        let app_error = match &result {
            AttemptResult::AppError { err, retryable } => Some(err.app_error(*retryable)?),
            AttemptResult::Ok { .. } | AttemptResult::Failed { .. } | AttemptResult::Cancelled => {
                None
            }
        };
        Ok(Self { result, app_error })
    }

    /// The result as the responder reported it, which an exact replay repeats.
    pub(crate) fn result(&self) -> &AttemptResult {
        &self.result
    }

    pub(crate) fn into_result(self) -> AttemptResult {
        self.result
    }
}

pub(crate) fn of_result(reported: &ReportedResult, stopping: bool) -> ResultOutcome {
    let declared = |executed| Outcome {
        app_error: reported.app_error.clone(),
        ..of_attempt(OutcomeCode::AppError, executed)
    };
    let (outcome, wins) = match &reported.result {
        AttemptResult::Ok { .. } => (of_attempt(OutcomeCode::Ok, Executed::Yes), true),
        AttemptResult::AppError {
            retryable: false, ..
        } => (declared(Executed::Yes), true),
        AttemptResult::AppError {
            retryable: true, ..
        } => (declared(Executed::No), false),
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
                detail_code: UNREQUESTED_CANCEL.to_owned(),
                ..of_attempt(OutcomeCode::ResponderFailed, Executed::Unknown)
            },
            false,
        ),
    };
    ResultOutcome { outcome, wins }
}

fn of_attempt(code: OutcomeCode, executed: Executed) -> Outcome {
    for_attempt(&of_code(code), executed)
}

pub(crate) fn of_code(code: OutcomeCode) -> Outcome {
    Outcome {
        code: code.into(),
        ..Outcome::default()
    }
}

/// Why an outcome the core passes in cannot be one it decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DecidedOutcomeError {
    #[error("an outcome the core decides cannot be {code}: only a responder's result is")]
    ResponderOnly { code: &'static str },
    #[error("an outcome the core decides needs an outcome code")]
    Unspecified,
    #[error("an outcome the core decides has the unknown outcome code {value}")]
    Unknown { value: i32 },
}

/// The code and details of an outcome the core decided, without what the Backend records itself.
pub(crate) fn decided(outcome: &Outcome) -> Result<Outcome, DecidedOutcomeError> {
    let code =
        OutcomeCode::try_from(outcome.code).map_err(|_unknown| DecidedOutcomeError::Unknown {
            value: outcome.code,
        })?;
    match code {
        OutcomeCode::Unspecified => Err(DecidedOutcomeError::Unspecified),
        OutcomeCode::Ok | OutcomeCode::AppError => Err(DecidedOutcomeError::ResponderOnly {
            code: code.as_str_name(),
        }),
        OutcomeCode::Rejected
        | OutcomeCode::Throttled
        | OutcomeCode::Overloaded
        | OutcomeCode::NoResponders
        | OutcomeCode::Unavailable
        | OutcomeCode::ResponderLost
        | OutcomeCode::ResponderFailed
        | OutcomeCode::DeadlineExceeded
        | OutcomeCode::Cancelled
        | OutcomeCode::StreamInterrupted
        | OutcomeCode::Incomplete
        | OutcomeCode::IdempotencyConflict
        | OutcomeCode::ResultExpired
        | OutcomeCode::Internal => Ok(for_attempt(outcome, Executed::Unspecified)),
    }
}

/// `source` as the outcome of one attempt.
pub(crate) fn for_attempt(source: &Outcome, executed: Executed) -> Outcome {
    Outcome {
        executed: executed.into(),
        attempts: 0,
        call_id: String::new(),
        ..source.clone()
    }
}

/// `source` as the outcome of a call.
pub(crate) fn for_call(
    source: &Outcome,
    call_id: CallId,
    attempts: u32,
    executed: Executed,
) -> Outcome {
    Outcome {
        executed: executed.into(),
        attempts,
        call_id: call_id.to_string(),
        ..source.clone()
    }
}

/// Whether a call executed, from whether a responder's result won it and whether each of its attempts executed.
pub(crate) fn call_executed(won: bool, attempts: impl IntoIterator<Item = Executed>) -> Executed {
    if won {
        return Executed::Yes;
    }
    let may_have_run = attempts
        .into_iter()
        .any(|executed| matches!(executed, Executed::Yes | Executed::Unknown));
    if may_have_run {
        Executed::Unknown
    } else {
        Executed::No
    }
}

#[cfg(test)]
#[path = "outcomes_test.rs"]
mod outcomes_test;
