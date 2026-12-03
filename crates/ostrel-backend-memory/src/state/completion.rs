use ostrel_backend::BackendError;
use ostrel_backend::types::{AppErrorBlobError, AttemptResult, Completion, Next};
use ostrel_proto::identifiers::{AttemptRef, Ts};

use super::State;
use super::outcomes::ReportedResult;
use crate::error::{MemoryBackendError, UnsupportedFeature};

/// Why the in-memory Backend refuses a result before looking at its attempt.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum CompleteError {
    #[error("completing needs {feature}, which the memory backend does not support yet")]
    Unsupported { feature: UnsupportedFeature },
    #[error("a result ends its attempt, so its continuation cannot be Next::Stop")]
    KeepsAttemptLive,
    #[error(transparent)]
    AppError(#[from] AppErrorBlobError),
}

impl From<CompleteError> for BackendError {
    fn from(error: CompleteError) -> Self {
        match error {
            CompleteError::Unsupported { feature } => {
                MemoryBackendError::Unsupported { feature }.into()
            }
            CompleteError::KeepsAttemptLive | CompleteError::AppError(_) => Self::Invalid {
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
        match next {
            Next::Final => {}
            Next::Stop { .. } => return Err(CompleteError::KeepsAttemptLive),
            Next::RetryAt(_) | Next::Redeliver { .. } | Next::StopAndRetryAt(_) => {
                return Err(CompleteError::Unsupported {
                    feature: UnsupportedFeature::Retries,
                });
            }
        }
        let reported = ReportedResult::parse(result)?;
        let Some(stored) = self.calls.get_mut(&attempt_ref.call_id, now) else {
            return Ok(Completion::Gone);
        };
        let (completion, effects) = stored.complete_result(attempt_ref, reported, now);
        self.apply_call_effects(attempt_ref.call_id, effects);
        Ok(completion)
    }
}

#[cfg(test)]
#[path = "completion_test.rs"]
mod completion_test;
