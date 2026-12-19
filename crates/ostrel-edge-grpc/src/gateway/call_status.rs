//! Where a call stands, as `GetCall` and `Cancel` answer it.

use ostrel_core::attachments::{CallLookup, CallRefused, CancelAnswer};
use ostrel_core::call_status::{self, CallStatusRefused};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::CallStatus;
use tonic::Status;

use crate::gateway::status::{INTERNAL_DETAIL, outcome_status};

/// Where the call a party asked about stands, or the status its question is refused with.
pub fn call_status(
    call_id: CallId,
    lookup: Result<CallLookup, CallRefused>,
    include_result: bool,
) -> Result<CallStatus, Status> {
    call_status::call_status(call_id, lookup, include_result).map_err(refusal_status)
}

/// Where the call a party just cancelled stands: the call's status for a party the attach rule admits, and
/// its state alone for one it refuses.
pub fn cancel_status(
    call_id: CallId,
    answer: Result<CancelAnswer, CallRefused>,
) -> Result<CallStatus, Status> {
    call_status::cancel_status(call_id, answer).map_err(refusal_status)
}

fn refusal_status(refused: CallStatusRefused) -> Status {
    match refused {
        CallStatusRefused::Rejected(outcome) => outcome_status(&outcome),
        CallStatusRefused::Internal => Status::internal(INTERNAL_DETAIL),
    }
}

#[cfg(test)]
#[path = "call_status_test.rs"]
mod call_status_test;
