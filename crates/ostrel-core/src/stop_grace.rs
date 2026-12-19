//! The optional bound on an attempt that keeps running after Ostrel asked it to stop.

use ostrel_backend::types::{
    ClaimId, ExpiryId, ExpiryKind, Next, Resolve, ResolveReason, ResolveTarget, Transition,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::AttemptRef;

/// What the stop grace of a stopping attempt did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopGraceEnded {
    /// The attempt counts as gone: it ended, and its call completed with the outcome it had pending, which
    /// releases the records and slots the call held.
    GaveUp,
    /// The attempt is not stopping, has already ended, or its grace has not run out — including the strict
    /// case of a call admitted without a stop grace, which bounds nothing. Nothing changed.
    Stale,
}

/// Gives up on an attempt that has been stopping longer than its call's stop grace.
///
/// The bound is the `housekeeping.stop_grace` the admission copied onto the call record, which the Backend
/// applies, so a configuration change never moves the grace of a call already running, and a call admitted
/// without one holds its records until its handler ends. Operators opt into releasing them from under a
/// handler that is still executing; the handler of the `StopGrace` reaper only carries their choice out.
pub async fn give_up_stopping(
    backend: &dyn Backend,
    entry: &ExpiryId,
    claim_id: &ClaimId,
    attempt: &AttemptRef,
) -> Result<StopGraceEnded, BackendError> {
    let ran_out = Resolve {
        reason: ResolveReason::StopGraceExpired,
        target: ResolveTarget::Attempt(attempt.clone()),
        next: Next::Final,
    };
    if matches!(backend.resolve(ran_out).await?, Transition::Applied(_)) {
        return Ok(StopGraceEnded::GaveUp);
    }
    backend
        .ack_expired(ExpiryKind::StopGrace, claim_id, std::slice::from_ref(entry))
        .await?;
    Ok(StopGraceEnded::Stale)
}

#[cfg(test)]
#[path = "stop_grace_test.rs"]
mod stop_grace_test;
