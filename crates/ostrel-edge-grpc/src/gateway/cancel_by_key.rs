//! A cancel that names the call by the idempotency key it was admitted under.

use ostrel_core::admission::caller::Caller;
use ostrel_core::cancellation::{CancelResult, KeyCancelRefused};
use ostrel_proto::ostrel::gateway::v1::{CallStatus, KeySelector};
use tonic::Status;

use crate::gateway::GatewayService;
use crate::gateway::call_status::call_status;
use crate::gateway::status::{INTERNAL_DETAIL, ProtocolViolation, code_of, parse_cancel_reason};

/// The capability a caller lists to cancel by key.
pub(super) const CAPABILITY: &str = "cancel_by_key";

/// What no call under the key, or none the party may cancel, is answered: the answer of a call id that is not
/// the party's own.
const UNKNOWN_CALL: &str = "unknown call";

const NEEDS_CAPABILITY: &str = "a cancel by idempotency key needs the cancel_by_key capability";

/// Cancels the call the party's own scope holds under the selector's key, and answers where it stands. A
/// caller that does not list the capability is not served the key form at all.
pub(super) async fn serve(
    service: &GatewayService,
    party: Caller,
    selector: &KeySelector,
    reason: &str,
    lists_capability: bool,
) -> Result<CallStatus, Status> {
    if !lists_capability {
        return Err(Status::unimplemented(NEEDS_CAPABILITY));
    }
    let op = selector
        .op
        .parse()
        .map_err(|not_an_op| ProtocolViolation::NotAnOpId(not_an_op).status())?;
    let reason = parse_cancel_reason(reason).map_err(|not_a_reason| not_a_reason.status())?;
    let answered = (service.calls.cancel_by_key)(
        party.clone(),
        op,
        selector.idempotency_key.clone(),
        reason,
        service.authentication.listener().clone(),
    )
    .await;
    match answered {
        Ok(CancelResult::Stopping { call_id, .. } | CancelResult::Finished { call_id, .. }) => {
            let looked_up = (service.calls.look_up_after_cancel)(
                call_id,
                service.authentication.listener().clone(),
            )
            .await;
            call_status(call_id, looked_up, true)
        }
        Ok(CancelResult::NotFound) => Err(Status::not_found(UNKNOWN_CALL)),
        Err(KeyCancelRefused::Backend(_)) => Err(Status::internal(INTERNAL_DETAIL)),
        Err(refused) => {
            let outcome = refused.outcome();
            Err(Status::new(
                code_of(outcome.reject_reason()),
                outcome.detail,
            ))
        }
    }
}

#[cfg(test)]
#[path = "cancel_by_key_test.rs"]
mod cancel_by_key_test;
