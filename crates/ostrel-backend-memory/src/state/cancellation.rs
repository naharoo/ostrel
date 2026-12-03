use ostrel_backend::BackendError;
use ostrel_backend::types::{CallSelector, CancelMark, CancelRequest, CancelResult};
use ostrel_proto::identifiers::Ts;

use super::State;
use crate::error::{MemoryBackendError, UnsupportedFeature};

/// The longest cancel reason, in characters, which reaches the responder and the audit log.
const MAX_REASON_CHARACTERS: usize = 256;

/// Why the in-memory Backend refuses a cancel before looking at its call.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum CancelError {
    #[error("cancelling needs {feature}, which the memory backend does not support yet")]
    Unsupported { feature: UnsupportedFeature },
    #[error("a cancel reason has {characters} characters, more than {MAX_REASON_CHARACTERS}")]
    ReasonTooLong { characters: usize },
}

impl From<CancelError> for BackendError {
    fn from(error: CancelError) -> Self {
        match error {
            CancelError::Unsupported { feature } => {
                MemoryBackendError::Unsupported { feature }.into()
            }
            CancelError::ReasonTooLong { .. } => Self::Invalid {
                detail: error.to_string(),
            },
        }
    }
}

impl State {
    /// Cancels the selected call, which completes it if no attempt of it was claimed and stops its attempts
    /// otherwise. Selecting a call by idempotency key needs its Dedup Record.
    pub(crate) fn cancel(
        &mut self,
        selector: &CallSelector,
        request: CancelRequest,
        now: Ts,
    ) -> Result<CancelResult, CancelError> {
        let call_id = match selector {
            CallSelector::CallId(call_id) => *call_id,
            CallSelector::IdempotencyKey { .. } => {
                return Err(CancelError::Unsupported {
                    feature: UnsupportedFeature::Dedup,
                });
            }
        };
        let characters = request.reason.chars().count();
        if characters > MAX_REASON_CHARACTERS {
            return Err(CancelError::ReasonTooLong { characters });
        }
        let Some(stored) = self.calls.get_mut(&call_id, now) else {
            return Ok(CancelResult::NotFound);
        };
        let mark = CancelMark {
            requested_at: now,
            reason: request.reason,
            by: request.by,
        };
        let (result, effects) = stored.cancel(mark, now);
        self.apply_call_effects(call_id, effects);
        Ok(result)
    }
}

#[cfg(test)]
#[path = "cancellation_test.rs"]
mod cancellation_test;
