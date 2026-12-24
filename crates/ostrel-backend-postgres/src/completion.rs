use ostrel_backend::types::{AppErrorBlobError, AttemptResult, Completion, Next, NextError};
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::AttemptRef;
use postgres_types::Type;

use crate::backend::PostgresBackend;
use crate::continuation::Continuation;
use crate::functions::unexpected;
use crate::moved::{is_final, moved, tag_of};
use crate::outcomes::ReportedResult;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum CompleteError {
    #[error(
        "a result ends its attempt, so its continuation cannot keep it live (Next::Stop, Next::StopAndRetryAt)"
    )]
    KeepsAttemptLive,
    #[error(transparent)]
    AppError(#[from] AppErrorBlobError),
    #[error(transparent)]
    Continuation(#[from] NextError),
}

impl From<CompleteError> for BackendError {
    fn from(error: CompleteError) -> Self {
        match error {
            CompleteError::KeepsAttemptLive
            | CompleteError::AppError(_)
            | CompleteError::Continuation(_) => Self::Invalid {
                detail: error.to_string(),
            },
        }
    }
}

impl PostgresBackend {
    pub(crate) async fn complete_attempt(
        &self,
        attempt: &AttemptRef,
        result: &AttemptResult,
        next: &Next,
    ) -> Result<Completion> {
        let function = "complete_attempt";
        let continuation = match next {
            Next::Stop { .. } | Next::StopAndRetryAt(_) => {
                return Err(CompleteError::KeepsAttemptLive.into());
            }
            Next::Final | Next::RetryAt(_) | Next::Redeliver { .. } => {
                Continuation::of(next).map_err(CompleteError::from)?
            }
        };
        let reported = ReportedResult::parse(result).map_err(CompleteError::from)?;
        let size = i64::try_from(result.size())
            .map_err(|_beyond| unexpected(function, "a result size in range"))?;
        let call_id = attempt.call_id.to_string();
        let branch = attempt.branch.to_string();
        let number = i32::try_from(attempt.attempt.get())
            .map_err(|_beyond| unexpected(function, "an attempt number in range"))?;
        let at = continuation.at();
        let span = continuation.span();
        let rows = self
            .mutate(
                function,
                &[
                    (&call_id, Type::TEXT),
                    (&branch, Type::TEXT),
                    (&number, Type::INT4),
                    (&reported.identity, Type::BYTEA),
                    (&reported.wins, Type::BOOL),
                    (&reported.running.code, Type::TEXT),
                    (&reported.running.executed, Type::TEXT),
                    (&reported.running.details, Type::BYTEA),
                    (&reported.stopping.code, Type::TEXT),
                    (&reported.stopping.executed, Type::TEXT),
                    (&reported.stopping.details, Type::BYTEA),
                    (&reported.payload, Type::BYTEA),
                    (&size, Type::INT8),
                    (&continuation.kind(), Type::TEXT),
                    (&at, Type::INT8),
                    (&span, Type::TEXT),
                ],
            )
            .await?;
        match tag_of(&rows, function)?.as_str() {
            "accepted" => Ok(Completion::Accepted {
                is_final: is_final(&rows, function)?,
                moved: moved(&rows, function)?,
            }),
            "already_completed" => Ok(Completion::AlreadyCompleted),
            "gone" => Ok(Completion::Gone),
            _ => Err(unexpected(function, "a known outcome")),
        }
    }
}

#[cfg(test)]
#[path = "completion_test.rs"]
mod completion_test;
