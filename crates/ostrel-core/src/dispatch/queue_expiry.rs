//! The expiry of an invocation nobody claimed.

use ostrel_backend::types::{
    ExpiryId, ExpiryKind, Next, Resolve, ResolveReason, ResolveTarget, Transition,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::{AttemptRef, CallId, OpIdError};

use super::op_of;
use super::pre_claim::PreClaimOutcome;

/// What the expiry of an unclaimed invocation did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueExpiry {
    /// The attempt ended with the outcome of an invocation nobody claimed.
    Ended(PreClaimOutcome),
    /// The invocation has moved on, or Backend time has reached the call's deadline, which then decides the
    /// outcome alone. The entry is acknowledged and nothing else changed.
    Stale,
}

/// Why the expiry of an invocation could not be handled. The entry stays due, so a reaper on any node handles
/// it again.
#[derive(Debug, thiserror::Error)]
pub enum QueueExpiryError {
    #[error("the record of call {call_id} names op {named:?}, which is not an op id: {error}")]
    OpNotAnOpId {
        call_id: CallId,
        named: String,
        error: OpIdError,
    },
    #[error(transparent)]
    Backend(#[from] BackendError),
}

/// Ends the attempt of an invocation nobody claimed before its queue expiry, with `OVERLOADED` while the op has
/// a live registration and `NO_RESPONDERS` otherwise. The Backend answers `Stale` once its clock has reached
/// the call's deadline, which keeps a redelivery whose queue expiry is the deadline from deciding the outcome
/// twice.
pub async fn expire_unclaimed(
    backend: &dyn Backend,
    entry: &ExpiryId,
    attempt: &AttemptRef,
) -> Result<QueueExpiry, QueueExpiryError> {
    let call_id = attempt.call_id;
    let Some(record) = backend.call(&call_id).await? else {
        return acknowledge(backend, entry).await;
    };
    let op = op_of(&record).map_err(|error| QueueExpiryError::OpNotAnOpId {
        call_id,
        named: record.init.op_id.clone(),
        error,
    })?;
    let outcome = PreClaimOutcome::unclaimed(&backend.members(&op).await?);
    let expired = Resolve {
        reason: ResolveReason::QueueExpired {
            outcome: outcome.outcome(),
        },
        target: ResolveTarget::Attempt(attempt.clone()),
        next: Next::Final,
    };
    match backend.resolve(expired).await? {
        Transition::Applied => Ok(QueueExpiry::Ended(outcome)),
        Transition::Stale => acknowledge(backend, entry).await,
    }
}

async fn acknowledge(
    backend: &dyn Backend,
    entry: &ExpiryId,
) -> Result<QueueExpiry, QueueExpiryError> {
    backend
        .ack_expired(ExpiryKind::Queue, std::slice::from_ref(entry))
        .await?;
    Ok(QueueExpiry::Stale)
}

#[cfg(test)]
#[path = "queue_expiry_test.rs"]
mod queue_expiry_test;
