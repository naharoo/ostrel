use ostrel_backend::types::{AppErrorBlobError, AttemptResult};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::ostrel::gateway::v1::{AppError, Executed, Outcome, OutcomeCode};
use prost::Message as _;
use tokio_postgres::Row;

use crate::functions::{column, field, unexpected, within};

const UNREQUESTED_CANCEL: &str = "UNREQUESTED_CANCEL";

/// The details a stored outcome keeps: everything of `outcome` that is not a field the Backend itself fills.
pub(crate) fn encoded_details(outcome: &Outcome) -> Vec<u8> {
    Outcome {
        reject_reason: outcome.reject_reason,
        app_error: outcome.app_error.clone(),
        detail: outcome.detail.clone(),
        detail_code: outcome.detail_code.clone(),
        retry_after: outcome.retry_after,
        ..Outcome::default()
    }
    .encode_to_vec()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DecidedOutcomeError {
    #[error("an outcome the core decides cannot be {code}: only a responder's result is")]
    ResponderOnly { code: &'static str },
    #[error("an outcome the core decides needs an outcome code")]
    Unspecified,
    #[error("an outcome the core decides has the unknown outcome code {value}")]
    Unknown { value: i32 },
}

impl From<DecidedOutcomeError> for BackendError {
    fn from(error: DecidedOutcomeError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

/// An outcome the core decides, validated: the code and the details it is stored with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DecidedOutcome {
    code: OutcomeCode,
    details: Vec<u8>,
}

impl DecidedOutcome {
    pub(crate) fn parse(outcome: &Outcome) -> Result<Self, DecidedOutcomeError> {
        let code = OutcomeCode::try_from(outcome.code).map_err(|_unknown| {
            DecidedOutcomeError::Unknown {
                value: outcome.code,
            }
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
            | OutcomeCode::Internal => Ok(Self {
                code,
                details: encoded_details(outcome),
            }),
        }
    }

    pub(crate) fn code(&self) -> OutcomeCode {
        self.code
    }

    pub(crate) fn details(&self) -> &[u8] {
        &self.details
    }
}

/// What an attempt ended with, as a function takes it: the code, whether the handler ran and the details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttemptOutcome {
    pub(crate) code: &'static str,
    pub(crate) executed: &'static str,
    pub(crate) details: Vec<u8>,
}

impl AttemptOutcome {
    fn of(code: OutcomeCode, executed: Executed) -> Self {
        Self {
            code: code.as_str_name(),
            executed: executed.as_str_name(),
            details: Vec::new(),
        }
    }

    fn with_details(self, details: &Outcome) -> Self {
        Self {
            details: encoded_details(details),
            ..self
        }
    }
}

/// A responder's result, as the call completes with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReportedResult {
    pub(crate) identity: Vec<u8>,
    pub(crate) wins: bool,
    pub(crate) running: AttemptOutcome,
    pub(crate) stopping: AttemptOutcome,
    pub(crate) payload: Vec<u8>,
}

impl ReportedResult {
    pub(crate) fn parse(result: &AttemptResult) -> Result<Self, AppErrorBlobError> {
        let declared = |app_error: AppError, executed| {
            AttemptOutcome::of(OutcomeCode::AppError, executed).with_details(&Outcome {
                app_error: Some(app_error),
                ..Outcome::default()
            })
        };
        let (wins, running, stopping) = match result {
            AttemptResult::Ok { .. } => {
                let ok = AttemptOutcome::of(OutcomeCode::Ok, Executed::Yes);
                (true, ok.clone(), ok)
            }
            AttemptResult::AppError { err, retryable } => {
                let app_error = err.app_error(*retryable)?;
                let executed = if *retryable {
                    Executed::No
                } else {
                    Executed::Yes
                };
                let ended = declared(app_error, executed);
                (!*retryable, ended.clone(), ended)
            }
            AttemptResult::Failed {
                detail,
                detail_code,
            } => {
                let failed = AttemptOutcome::of(OutcomeCode::ResponderFailed, Executed::Unknown)
                    .with_details(&Outcome {
                        detail: detail.clone(),
                        detail_code: detail_code.clone(),
                        ..Outcome::default()
                    });
                (false, failed.clone(), failed)
            }
            AttemptResult::Cancelled => (
                false,
                AttemptOutcome::of(OutcomeCode::ResponderFailed, Executed::Unknown).with_details(
                    &Outcome {
                        detail_code: UNREQUESTED_CANCEL.to_owned(),
                        ..Outcome::default()
                    },
                ),
                AttemptOutcome::of(OutcomeCode::Cancelled, Executed::Unknown),
            ),
        };
        let payload = match result {
            AttemptResult::Ok { result } => result.to_vec(),
            AttemptResult::AppError { .. }
            | AttemptResult::Failed { .. }
            | AttemptResult::Cancelled => Vec::new(),
        };
        Ok(Self {
            identity: replay_identity(result),
            wins,
            running,
            stopping,
            payload,
        })
    }
}

/// What tells two completions of one attempt apart: the result as a length-prefixed sequence of its parts.
fn replay_identity(result: &AttemptResult) -> Vec<u8> {
    let parts: Vec<&[u8]> = match result {
        AttemptResult::Ok { result } => vec![b"ok", result],
        AttemptResult::AppError { err, retryable } => {
            vec![b"app_error", &err.0, if *retryable { b"1" } else { b"0" }]
        }
        AttemptResult::Failed {
            detail,
            detail_code,
        } => vec![b"failed", detail.as_bytes(), detail_code.as_bytes()],
        AttemptResult::Cancelled => vec![b"cancelled"],
    };
    let mut identity = Vec::new();
    for part in parts {
        identity.extend_from_slice(&u64::try_from(part.len()).unwrap_or(u64::MAX).to_be_bytes());
        identity.extend_from_slice(part);
    }
    identity
}

/// The outcome stored in the four columns of `row` from `first` on, or none when the code column is null.
pub(crate) fn outcome_at(
    row: &Row,
    first: usize,
    call_id: &str,
    function: &'static str,
) -> Result<Option<Outcome>> {
    outcome_of(
        column(row, first)?,
        column(row, first + 1)?,
        column(row, first + 2)?,
        column(row, first + 3)?,
        call_id,
        function,
    )
}

/// The outcome stored in the columns `{prefix}_code`, `{prefix}_executed`, `{prefix}_attempts` and
/// `{prefix}_details` of `row`, or none when the code column is null.
pub(crate) fn outcome_named(
    row: &Row,
    prefix: &str,
    call_id: &str,
    function: &'static str,
) -> Result<Option<Outcome>> {
    outcome_of(
        field(row, &format!("{prefix}_code"))?,
        field(row, &format!("{prefix}_executed"))?,
        field(row, &format!("{prefix}_attempts"))?,
        field(row, &format!("{prefix}_details"))?,
        call_id,
        function,
    )
}

fn outcome_of(
    code: Option<String>,
    executed: Option<String>,
    attempts: Option<i32>,
    details: Option<Vec<u8>>,
    call_id: &str,
    function: &'static str,
) -> Result<Option<Outcome>> {
    let Some(code) = code else {
        return Ok(None);
    };
    let code =
        OutcomeCode::from_str_name(&code).ok_or_else(|| unexpected(function, "an outcome code"))?;
    let executed = executed
        .map(|name| {
            Executed::from_str_name(&name).ok_or_else(|| unexpected(function, "an execution"))
        })
        .transpose()?
        .unwrap_or(Executed::Unspecified);
    let attempts = attempts
        .map(|attempts| within::<u32>(i64::from(attempts), function))
        .transpose()?
        .unwrap_or(0);
    let details = Outcome::decode(details.unwrap_or_default().as_slice())
        .map_err(|_undecodable| unexpected(function, "encoded outcome details"))?;
    Ok(Some(Outcome {
        code: code.into(),
        executed: executed.into(),
        attempts,
        call_id: call_id.to_owned(),
        ..details
    }))
}

#[cfg(test)]
#[path = "outcomes_test.rs"]
mod outcomes_test;
