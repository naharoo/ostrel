use ostrel_backend::BackendError;
use ostrel_backend::types::{AppErrorBlobError, AttemptResult, Completion, Next, NextError};
use ostrel_gateway_proto::identifiers::AttemptRef;
use ostrel_values::Ts;

use super::State;
use super::outcomes::ReportedResult;

/// Why the in-memory Backend refuses a result before looking at its attempt.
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

impl State {
    /// Records a responder's result for its attempt; a result for an unknown call is gone. A declared error is read
    /// from its blob first, and a malformed one is refused before anything changes.
    pub(crate) fn complete(
        &mut self,
        attempt_ref: &AttemptRef,
        result: AttemptResult,
        next: &Next,
        now: Ts,
    ) -> Result<Completion, CompleteError> {
        next.check_range()?;
        match next {
            Next::Final | Next::RetryAt(_) | Next::Redeliver { .. } => {}
            Next::Stop { .. } | Next::StopAndRetryAt(_) => {
                return Err(CompleteError::KeepsAttemptLive);
            }
        }
        let reported = ReportedResult::parse(result)?;
        let Some(stored) = self.calls.get_mut(&attempt_ref.call_id, now) else {
            return Ok(Completion::Gone);
        };
        let (completion, effects) = stored.complete_result(attempt_ref, reported, next, now);
        self.apply_call_effects(attempt_ref.call_id, effects);
        Ok(completion)
    }
}

#[cfg(test)]
#[path = "completion_test.rs"]
mod completion_test;
