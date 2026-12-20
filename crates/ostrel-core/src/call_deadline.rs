//! The end a call's own deadline makes of it, from whichever state it is in.

use ostrel_backend::types::{
    ClaimId, ExpiryId, ExpiryKind, Next, Resolve, ResolveReason, ResolveTarget, Transition,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::CallId;

/// What the call deadline did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadlineReached {
    /// The deadline decided the call: it is `COMPLETED(DEADLINE_EXCEEDED)` if no attempt of it is live,
    /// otherwise that outcome is pending while its attempts stop.
    Applied,
    /// Backend time has not reached the deadline, the call is terminal, or another node already handled it.
    /// Nothing changed.
    Stale,
}

/// Ends the call at its deadline: the Backend removes the invocations it had queued and either completes it or
/// stops its live attempt with `DEADLINE_EXCEEDED` pending. Idempotent and checked against Backend time, so
/// any number of nodes may call it, as early as their own clocks suggest, with one transition as the result.
pub async fn reach_deadline(
    backend: &dyn Backend,
    call_id: CallId,
) -> Result<DeadlineReached, BackendError> {
    let reached = Resolve {
        reason: ResolveReason::Deadline,
        target: ResolveTarget::Call(call_id),
        next: Next::Final,
    };
    Ok(match backend.resolve(reached).await? {
        Transition::Applied(_) => DeadlineReached::Applied,
        Transition::Stale => DeadlineReached::Stale,
    })
}

/// The `CallDeadline` reaper's handler. The transition out of a non-terminal state removes the entry itself, so
/// the entry is only acknowledged when the call had already moved on.
pub async fn deadline_due(
    backend: &dyn Backend,
    entry: &ExpiryId,
    claim_id: &ClaimId,
    call_id: CallId,
) -> Result<DeadlineReached, BackendError> {
    let reached = reach_deadline(backend, call_id).await?;
    if reached == DeadlineReached::Stale {
        backend
            .ack_expired(
                ExpiryKind::CallDeadline,
                claim_id,
                std::slice::from_ref(entry),
            )
            .await?;
    }
    Ok(reached)
}

#[cfg(test)]
#[path = "call_deadline_test.rs"]
mod call_deadline_test;
