//! Cancelling a call, for every party attached to it.

use ostrel_backend::types::{CallSelector, CancelReason, CancelRequest};
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::CallId;

pub use ostrel_backend::types::CancelResult;

/// Requests that the call stop. A call none of whose attempts was claimed completes `CANCELLED` and is
/// guaranteed not to have executed; a running one keeps running with `CANCELLED` as its pending outcome while
/// its attempt stops, so the parties waiting on it have their answer without waiting for the handler.
/// Idempotent: a call that already finished keeps the outcome it has, and a second cancel of a stopping call
/// changes nothing.
///
/// `by` is the principal that asked, which the record and the audit log keep beside the reason.
pub async fn cancel(
    backend: &dyn Backend,
    call_id: CallId,
    reason: &CancelReason,
    by: &str,
) -> Result<CancelResult, BackendError> {
    backend
        .cancel(
            CallSelector::CallId(call_id),
            CancelRequest {
                reason: reason.as_str().to_owned(),
                by: by.to_owned(),
            },
        )
        .await
}

#[cfg(test)]
#[path = "cancellation_test.rs"]
mod cancellation_test;
