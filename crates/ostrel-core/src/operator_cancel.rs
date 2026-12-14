//! The operator's cancel of a call.
//!
//! An operator of the control plane can always cancel a call: no op's cancel rule, no Listener's exposure and no
//! scope judges it, and the call is not read first. The principal the record and the audit log keep is the
//! operator's subject.

use ostrel_backend::types::{CallSelector, CancelRequest};
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::CallId;

pub use ostrel_backend::types::{CancelReason, CancelReasonError, CancelResult};

/// The cancels the control plane makes.
pub struct OperatorCancels<'a> {
    backend: &'a dyn Backend,
}

impl<'a> OperatorCancels<'a> {
    pub fn new(backend: &'a dyn Backend) -> Self {
        Self { backend }
    }

    /// Stops the call on behalf of the operator `by`. The Backend answers as it does to every cancel: a call no
    /// attempt claimed completes `CANCELLED`, a running one is asked to stop, a finished one keeps its outcome.
    pub async fn cancel(
        &self,
        call_id: CallId,
        by: &str,
        reason: &CancelReason,
    ) -> Result<CancelResult, BackendError> {
        self.backend
            .cancel(
                CallSelector::CallId(call_id),
                CancelRequest {
                    reason: reason.as_str().to_owned(),
                    by: by.to_owned(),
                },
            )
            .await
    }
}

#[cfg(test)]
#[path = "operator_cancel_test.rs"]
mod operator_cancel_test;
