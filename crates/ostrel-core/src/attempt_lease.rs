//! The end of an attempt whose responder stopped renewing its lease.

use ostrel_backend::types::{
    ExpiryId, ExpiryKind, Next, Resolve, ResolveReason, ResolveTarget, Transition,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::AttemptRef;

/// What the expiry of an attempt's lease did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptLeaseEnded {
    /// The attempt ended without a result, and its call completed: `RESPONDER_LOST`, or the outcome the call
    /// already had pending while the attempt was stopping.
    Ended,
    /// The attempt is still live, so its lease was renewed between the claim and the transition. The entry is
    /// left where the renewal moved it.
    Renewed,
    /// No live attempt of that number is left: it ended, or its call is gone. The entry is acknowledged.
    Gone,
}

/// The `AttemptLease` reaper's handler: the responder holding the attempt stopped heartbeating, so Ostrel ends
/// the attempt rather than wait out the call's deadline for a responder that may never come back.
///
/// The continuation is always final. An attempt that was stopping ends without any retry decision, and the
/// completion rule the Backend applies gives its call the outcome it had pending; an attempt that was running
/// ends `RESPONDER_LOST`, which an at-most-once call cannot retry on — the registry refuses a contract that
/// asks it to — and the core loop has no retries at all.
///
/// Unlike every other handler, this one does not acknowledge an entry the Backend answered `Stale`: a
/// heartbeat renews an attempt's lease and moves its entry, so an entry acknowledged here would leave a live
/// attempt with nothing watching it. It is acknowledged only once no live attempt of that number is left,
/// which is the only `Stale` that will never need the entry again.
pub async fn lease_lost(
    backend: &dyn Backend,
    entry: &ExpiryId,
    attempt: &AttemptRef,
) -> Result<AttemptLeaseEnded, BackendError> {
    let lost = Resolve {
        reason: ResolveReason::AttemptLost,
        target: ResolveTarget::Attempt(attempt.clone()),
        next: Next::Final,
    };
    if matches!(backend.resolve(lost).await?, Transition::Applied(_)) {
        return Ok(AttemptLeaseEnded::Ended);
    }
    if live(backend, attempt).await? {
        return Ok(AttemptLeaseEnded::Renewed);
    }
    backend
        .ack_expired(ExpiryKind::AttemptLease, std::slice::from_ref(entry))
        .await?;
    Ok(AttemptLeaseEnded::Gone)
}

/// Whether the attempt has not ended, which is what tells a lease a heartbeat renewed from one whose attempt
/// is over.
async fn live(backend: &dyn Backend, attempt: &AttemptRef) -> Result<bool, BackendError> {
    let Some(record) = backend.call(&attempt.call_id).await? else {
        return Ok(false);
    };
    Ok(record
        .branches
        .iter()
        .filter(|branch| branch.branch == attempt.branch)
        .flat_map(|branch| &branch.attempts)
        .any(|made| made.attempt == attempt.attempt && made.ended_at.is_none()))
}

#[cfg(test)]
#[path = "attempt_lease_test.rs"]
mod attempt_lease_test;
