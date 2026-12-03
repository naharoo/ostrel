//! How the Redis Backend records outcomes: what a responder's result makes of its attempt, which outcomes the core
//! may decide, and how scripts store an outcome. Scripts hold an outcome as its code and execution by proto name,
//! the attempts it counts, and its details encoded as an `Outcome` they never read; the call id is the call's own.

use bytes::Bytes;
use ostrel_backend::types::{AppErrorBlobError, AttemptResult};
use ostrel_backend::{BackendError, Result};
use ostrel_proto::ostrel::gateway::v1::{AppError, Executed, Outcome, OutcomeCode};
use redis::Value;

use crate::reply::Fields;
use crate::scripts::ScriptArgs;

/// The detail code of a `Cancelled` result for an attempt nobody asked to stop.
const UNREQUESTED_CANCEL: &str = "UNREQUESTED_CANCEL";

/// `outcome` without its code, execution, attempts and call id, encoded; empty when it has no details.
pub(crate) fn encoded_details(outcome: &Outcome) -> Vec<u8> {
    prost::Message::encode_to_vec(&Outcome {
        reject_reason: outcome.reject_reason,
        app_error: outcome.app_error.clone(),
        detail: outcome.detail.clone(),
        detail_code: outcome.detail_code.clone(),
        retry_after: outcome.retry_after,
        ..Outcome::default()
    })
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

impl From<DecidedOutcomeError> for BackendError {
    fn from(error: DecidedOutcomeError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

/// An outcome the core decided: a code only the core decides, and its details. What only the Backend knows (the
/// call id, the attempts made, whether the call executed) is not taken from the core.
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

/// How one attempt ended, as a script records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AttemptOutcome {
    code: OutcomeCode,
    executed: Executed,
    details: Vec<u8>,
}

impl AttemptOutcome {
    fn of(code: OutcomeCode, executed: Executed) -> Self {
        Self {
            code,
            executed,
            details: Vec::new(),
        }
    }

    fn with_details(self, details: &Outcome) -> Self {
        Self {
            details: encoded_details(details),
            ..self
        }
    }

    fn push_args(&self, args: ScriptArgs) -> ScriptArgs {
        args.text(self.code.as_str_name())
            .text(self.executed.as_str_name())
            .bytes(&self.details)
    }
}

/// What a responder's result makes of its attempt, worked out before the script applies it, which alone knows
/// whether the attempt is stopping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReportedResult {
    /// What an exact replay of the result repeats.
    identity: Vec<u8>,
    /// Whether the result is final for the call whatever else is pending: an OK or a non-retryable declared error.
    wins: bool,
    /// The attempt's outcome while nobody asked it to stop.
    running: AttemptOutcome,
    /// The attempt's outcome once it is stopping.
    stopping: AttemptOutcome,
    /// The response an OK carries, kept as the call's stored result if it wins; empty for every other result.
    payload: Vec<u8>,
}

impl ReportedResult {
    /// A declared error is read from its blob, and a malformed one refused.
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

    /// Appends the identity, whether the result wins, the attempt's outcome while running and once stopping, and
    /// the response payload.
    pub(crate) fn push_args(&self, args: ScriptArgs) -> ScriptArgs {
        let args = args
            .bytes(&self.identity)
            .text(if self.wins { "1" } else { "0" });
        self.stopping
            .push_args(self.running.push_args(args))
            .bytes(&self.payload)
    }
}

/// Every field of the result, each prefixed with its length, so two results share an identity only when they are
/// equal.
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
        identity.extend_from_slice(&(part.len() as u64).to_be_bytes());
        identity.extend_from_slice(part);
    }
    identity
}

/// Reads nothing, for no outcome, or `code, executed, attempts, details`, as the outcome of an attempt.
pub(crate) fn read_outcome(mut fields: Fields) -> Result<Option<Outcome>> {
    if fields.is_empty() {
        return Ok(None);
    }
    let code = named(&mut fields, "an outcome code", OutcomeCode::from_str_name)?;
    let executed = named(&mut fields, "an execution", Executed::from_str_name)?;
    let attempts = fields.number()?;
    let details = fields.bytes()?;
    let details = <Outcome as prost::Message>::decode(details.clone())
        .map_err(|_undecodable| undecodable_details(&fields, &details))?;
    fields.finish()?;
    Ok(Some(Outcome {
        code: code.into(),
        executed: executed.into(),
        attempts,
        call_id: String::new(),
        ..details
    }))
}

/// Reads an outcome as [`read_outcome`] does, as the outcome of the call `call_id`.
pub(crate) fn call_outcome(fields: Fields, call_id: &str) -> Result<Option<Outcome>> {
    Ok(read_outcome(fields)?.map(|outcome| Outcome {
        call_id: call_id.to_owned(),
        ..outcome
    }))
}

fn named<T>(
    fields: &mut Fields,
    expected: &'static str,
    from_name: fn(&str) -> Option<T>,
) -> Result<T> {
    let name = fields.text()?;
    match from_name(&name) {
        Some(value) => Ok(value),
        None => Err(fields.unexpected(expected, &Value::BulkString(name.into_bytes()))),
    }
}

fn undecodable_details(fields: &Fields, details: &Bytes) -> BackendError {
    fields.unexpected(
        "encoded outcome details",
        &Value::BulkString(details.to_vec()),
    )
}

#[cfg(test)]
#[path = "outcomes_test.rs"]
mod outcomes_test;
