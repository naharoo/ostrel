//! Cancelling a call, for every party attached to it.

use std::time::SystemTime;

use ostrel_backend::Backend;
use ostrel_backend::types::{CallSelector, CancelRequest};
use ostrel_proto::identifiers::CallId;

pub use ostrel_backend::types::{
    CallMove, CancelReason, CancelReasonError, CancelResult, Made, Moved,
};

use crate::admission::caller::Caller;
use crate::attachments::CallRefused;
use crate::call_authz::{CallAuthz, log_refusal};

/// The cancels of one node: it reads the call a party named, applies the op's cancel rule to that party, and
/// asks the Backend to stop the call.
pub struct Cancellations<'a> {
    backend: &'a dyn Backend,
    authz: CallAuthz<'a>,
}

impl<'a> Cancellations<'a> {
    pub fn new(backend: &'a dyn Backend, authz: CallAuthz<'a>) -> Self {
        Self { backend, authz }
    }

    /// Requests on `party`'s behalf that the call stop. A call none of whose attempts was claimed completes
    /// `CANCELLED` and is guaranteed not to have executed; a running one keeps running with `CANCELLED` as its
    /// pending outcome while its attempt stops, so the parties waiting on it have their answer without waiting
    /// for the handler. Idempotent: a call that already finished keeps the outcome it has, and a second cancel
    /// of a stopping call changes nothing.
    ///
    /// A party the op's cancel rule refuses is answered `NotFound`, exactly as a party that named a call that
    /// does not exist, so a cancel never confirms a call id. The principal the record and the audit log keep
    /// is the one the node authenticated, never one a caller supplied.
    pub async fn cancel(
        &self,
        party: &Caller,
        call_id: CallId,
        reason: &CancelReason,
    ) -> Result<CancelResult, CallRefused> {
        let Some(record) = self
            .backend
            .call(&call_id)
            .await
            .map_err(CallRefused::Backend)?
        else {
            return Ok(CancelResult::NotFound);
        };
        if let Err(not_authorized) =
            self.authz
                .authorize_cancel(party, call_id, &record, SystemTime::now())
        {
            log_refusal(&not_authorized);
            return Ok(CancelResult::NotFound);
        }
        self.backend
            .cancel(
                CallSelector::CallId(call_id),
                CancelRequest {
                    reason: reason.as_str().to_owned(),
                    by: party.client.id.clone(),
                },
            )
            .await
            .map_err(CallRefused::Backend)
    }
}

#[cfg(test)]
#[path = "cancellation_test.rs"]
mod cancellation_test;
