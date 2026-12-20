//! The end of the time an attempt may go without reporting progress.

use ostrel_backend::types::{
    ClaimId, ExpiryId, ExpiryKind, Next, Resolve, ResolveReason, ResolveTarget, Transition,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::AttemptRef;
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};

use crate::attempt_end::next_after;
use crate::retry_decision::{BackoffDraw, PROGRESS_TIMEOUT};

/// What the expiry of an attempt's progress interval did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SilentAttempt {
    /// The attempt is stopping, and its call waits for it with `RESPONDER_FAILED/PROGRESS_TIMEOUT` pending.
    Stopped,
    /// The attempt is stopping and no longer the current one, and its call waits in backoff for the retry the
    /// policy asks for. The attempt may still win with a late result.
    StoppedForRetry,
    /// No attempt of that number was due to stop: it ended, reported progress since, or its call is gone. The
    /// entry is acknowledged.
    Stale,
}

/// The `Progress` reaper's handler: the attempt reported no progress within its interval, so Ostrel tells it
/// to stop and decides what its call does meanwhile.
///
/// A heartbeat is not progress, so only the Backend knows from a report whether the entry is still due: it
/// answers a stop of an attempt that reported since as stale. The continuation is the one rule every end of an
/// attempt asks, as for an attempt timeout.
pub async fn stop_silent_attempt(
    backend: &dyn Backend,
    entry: &ExpiryId,
    claim_id: &ClaimId,
    attempt: &AttemptRef,
    draw: &BackoffDraw<'_>,
) -> Result<SilentAttempt, BackendError> {
    let Some(record) = backend.call(&attempt.call_id).await? else {
        return acknowledge(backend, entry, claim_id).await;
    };
    let silent = Outcome {
        code: OutcomeCode::ResponderFailed.into(),
        detail_code: PROGRESS_TIMEOUT.to_owned(),
        ..Outcome::default()
    };
    let next = next_after(
        &record,
        &attempt.branch,
        attempt.attempt,
        &silent,
        backend.now().await?,
        draw,
    );
    let retried = matches!(next, Next::StopAndRetryAt(_));
    let stop = Resolve {
        reason: ResolveReason::ProgressMissed,
        target: ResolveTarget::Attempt(attempt.clone()),
        next,
    };
    if matches!(backend.resolve(stop).await?, Transition::Applied(_)) {
        return Ok(if retried {
            SilentAttempt::StoppedForRetry
        } else {
            SilentAttempt::Stopped
        });
    }
    acknowledge(backend, entry, claim_id).await
}

async fn acknowledge(
    backend: &dyn Backend,
    entry: &ExpiryId,
    claim_id: &ClaimId,
) -> Result<SilentAttempt, BackendError> {
    backend
        .ack_expired(ExpiryKind::Progress, claim_id, std::slice::from_ref(entry))
        .await?;
    Ok(SilentAttempt::Stale)
}

#[cfg(test)]
#[path = "progress_timeout_test.rs"]
mod progress_timeout_test;
