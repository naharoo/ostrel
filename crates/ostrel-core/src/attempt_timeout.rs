//! The end of the time an attempt may run.

use ostrel_backend::types::{
    ClaimId, ExpiryId, ExpiryKind, Next, Resolve, ResolveReason, ResolveTarget, Transition,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::AttemptRef;
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};

use crate::attempt_end::next_after;
use crate::retry_decision::{ATTEMPT_TIMEOUT, BackoffDraw};

/// What the expiry of an attempt's timeout did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimedOutAttempt {
    /// The attempt is stopping, and its call waits for it with `DEADLINE_EXCEEDED` pending.
    Stopped,
    /// The attempt is stopping and no longer the current one, and its call waits in backoff for the retry the
    /// policy asks for. The attempt may still win with a late result.
    StoppedForRetry,
    /// No live attempt of that number is left to stop: it ended, or its call is gone. The entry is
    /// acknowledged.
    Stale,
}

/// The `AttemptTimeout` reaper's handler: the attempt ran longer than its call allows an attempt, so Ostrel
/// tells it to stop and decides what its call does meanwhile.
///
/// The attempt stays live: its handler may still be running, so the call is neither completed nor, for an
/// at-most-once call, allowed to start another attempt beside it. The continuation is the one rule every end of
/// an attempt asks, so a policy that retries a timeout of an at-least-once call decides it like any other
/// retry.
pub async fn stop_timed_out_attempt(
    backend: &dyn Backend,
    entry: &ExpiryId,
    claim_id: &ClaimId,
    attempt: &AttemptRef,
    draw: &BackoffDraw<'_>,
) -> Result<TimedOutAttempt, BackendError> {
    let Some(record) = backend.call(&attempt.call_id).await? else {
        return acknowledge(backend, entry, claim_id).await;
    };
    let timed_out = Outcome {
        code: OutcomeCode::DeadlineExceeded.into(),
        detail_code: ATTEMPT_TIMEOUT.to_owned(),
        ..Outcome::default()
    };
    let next = next_after(
        &record,
        &attempt.branch,
        attempt.attempt,
        &timed_out,
        backend.now().await?,
        draw,
    );
    let retried = matches!(next, Next::StopAndRetryAt(_));
    let stop = Resolve {
        reason: ResolveReason::AttemptTimedOut,
        target: ResolveTarget::Attempt(attempt.clone()),
        next,
    };
    if matches!(backend.resolve(stop).await?, Transition::Applied(_)) {
        return Ok(if retried {
            TimedOutAttempt::StoppedForRetry
        } else {
            TimedOutAttempt::Stopped
        });
    }
    acknowledge(backend, entry, claim_id).await
}

async fn acknowledge(
    backend: &dyn Backend,
    entry: &ExpiryId,
    claim_id: &ClaimId,
) -> Result<TimedOutAttempt, BackendError> {
    backend
        .ack_expired(
            ExpiryKind::AttemptTimeout,
            claim_id,
            std::slice::from_ref(entry),
        )
        .await?;
    Ok(TimedOutAttempt::Stale)
}

#[cfg(test)]
#[path = "attempt_timeout_test.rs"]
mod attempt_timeout_test;
