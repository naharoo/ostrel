use ostrel_backend::BackendError;
use ostrel_backend::types::{Admission, ExpiryKind, Made, NewCall};
use ostrel_proto::identifiers::Ts;

use super::State;
use super::calls::{AdmitCallError, Admitted};
use super::expiry::call_entry;
use super::time::{TtlError, expires_at};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AdmitError {
    #[error(transparent)]
    Call(#[from] AdmitCallError),
    #[error("the dispatch grace is unusable: {0}")]
    DispatchGrace(#[from] TtlError),
}

impl From<AdmitError> for BackendError {
    fn from(error: AdmitError) -> Self {
        match error {
            AdmitError::Call(call) => call.into(),
            AdmitError::DispatchGrace(_) => Self::Invalid {
                detail: error.to_string(),
            },
        }
    }
}

impl State {
    /// Stores a new call `ADMITTED` with its `Dispatch` watchdog and `CallDeadline` entries. A replay of an
    /// admitted call returns the same admission and changes nothing.
    pub(crate) fn admit(&mut self, call: NewCall, now: Ts) -> Result<Admission, AdmitError> {
        let dispatch_due = expires_at(now, call.dispatch_grace)?;
        let call_id = call.call_id;
        let deadline = call.deadline;
        let made = match self.calls.admit(call, now)? {
            Admitted::New => {
                self.expiry
                    .schedule(call_entry(ExpiryKind::Dispatch, call_id), dispatch_due);
                self.expiry
                    .schedule(call_entry(ExpiryKind::CallDeadline, call_id), deadline);
                Made::New
            }
            Admitted::Replayed => Made::Replay,
        };
        Ok(Admission::Admitted { call_id, made })
    }
}

#[cfg(test)]
#[path = "admission_test.rs"]
mod admission_test;
