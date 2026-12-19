//! The end of an attempt whose responder stopped renewing its lease.

use ostrel_backend::types::{
    CallRecord, ClaimId, ExpiryId, ExpiryKind, Next, Resolve, ResolveReason, ResolveTarget,
    Transition,
};
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::AttemptRef;
use ostrel_gateway_proto::ostrel::Delivery;
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};

use crate::attempt_end::{allows_retries, next_after};
use crate::call_log::LogTrace;
use crate::dispatch::retry_timers::RetryTimers;
use crate::retry_decision::BackoffDraw;
use crate::span_id_draw::SpanIdDraw;

/// What the expiry of an attempt's lease did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttemptLeaseEnded {
    /// The attempt ended without a result, and its call completed: `RESPONDER_LOST`, or the outcome the call
    /// already had pending while the attempt was stopping.
    Ended,
    /// The attempt ended `RESPONDER_LOST`, and its call is queued again in the group the attempt was claimed
    /// from, as the next attempt.
    Redelivered,
    /// The attempt ended `RESPONDER_LOST`, and its call waits for the retry its policy asks for.
    Retried,
    /// The attempt is still live, so its lease was renewed between the claim and the transition. The entry is
    /// left where the renewal moved it.
    Renewed,
    /// No live attempt of that number is left: it ended, or its call is gone. The entry is acknowledged.
    Gone,
}

/// The `AttemptLease` reaper's handler: the responder holding the attempt stopped heartbeating, so Ostrel ends
/// the attempt rather than wait out the call's deadline for a responder that may never come back.
///
/// The running current attempt of an at-least-once call is redelivered while its redeliveries and its deadline
/// allow. Every other attempt ends with a final continuation: one that was stopping ends without any retry
/// decision, and the completion rule the Backend applies gives its call the outcome it had pending; an
/// at-most-once attempt ends `RESPONDER_LOST`, which it cannot retry on — the registry refuses a contract that
/// asks it to.
///
/// Unlike every other handler, this one does not acknowledge an entry the Backend answered `Stale`: a
/// heartbeat renews an attempt's lease and moves its entry, so an entry acknowledged here would leave a live
/// attempt with nothing watching it. It is acknowledged only once no live attempt of that number is left,
/// which is the only `Stale` that will never need the entry again.
///
/// `draw` decides the jitter of the backoff of a retry, and `span_ids` the id of the span of a redelivered
/// attempt.
pub async fn lease_lost(
    backend: &dyn Backend,
    entry: &ExpiryId,
    claim_id: &ClaimId,
    attempt: &AttemptRef,
    draw: &BackoffDraw<'_>,
    span_ids: &SpanIdDraw<'_>,
    retries: &RetryTimers,
) -> Result<AttemptLeaseEnded, BackendError> {
    let Continuation { next, trace } = continuation(backend, attempt, draw, span_ids).await?;
    let ended = match next {
        Next::Redeliver { .. } => AttemptLeaseEnded::Redelivered,
        Next::RetryAt(_) => AttemptLeaseEnded::Retried,
        Next::Final | Next::Stop { .. } | Next::StopAndRetryAt(_) => AttemptLeaseEnded::Ended,
    };
    let lost = Resolve {
        reason: ResolveReason::AttemptLost,
        target: ResolveTarget::Attempt(attempt.clone()),
        next,
    };
    let transition = backend.resolve(lost.clone()).await?;
    retries.after_resolve(&lost, &transition, trace);
    if matches!(transition, Transition::Applied(_)) {
        return Ok(ended);
    }
    if live(backend, attempt).await? {
        return Ok(AttemptLeaseEnded::Renewed);
    }
    backend
        .ack_expired(
            ExpiryKind::AttemptLease,
            claim_id,
            std::slice::from_ref(entry),
        )
        .await?;
    Ok(AttemptLeaseEnded::Gone)
}

/// What follows a lost attempt, and the trace of its call where the record that decided it had one.
struct Continuation {
    next: Next,
    trace: Option<LogTrace>,
}

/// What follows a lost attempt: a redelivery that waits in the group for as long as the deadline allows, or
/// the end of the attempt.
async fn continuation(
    backend: &dyn Backend,
    attempt: &AttemptRef,
    draw: &BackoffDraw<'_>,
    span_ids: &SpanIdDraw<'_>,
) -> Result<Continuation, BackendError> {
    let Some(record) = backend.call(&attempt.call_id).await? else {
        return Ok(Continuation {
            next: Next::Final,
            trace: None,
        });
    };
    let next = next_of_lost(backend, attempt, draw, span_ids, &record).await?;
    Ok(Continuation {
        next,
        trace: LogTrace::of_record(&record),
    })
}

async fn next_of_lost(
    backend: &dyn Backend,
    attempt: &AttemptRef,
    draw: &BackoffDraw<'_>,
    span_ids: &SpanIdDraw<'_>,
    record: &CallRecord,
) -> Result<Next, BackendError> {
    let Some(snapshot) = &record.init.policy else {
        return Ok(Next::Final);
    };
    let Some(branch) = record
        .branches
        .iter()
        .find(|branch| branch.branch == attempt.branch)
    else {
        return Ok(Next::Final);
    };
    let redeliverable = snapshot.delivery == i32::from(Delivery::AtLeastOnce)
        && branch.current_attempt == attempt.attempt
        && branch.pending_outcome.is_none()
        && branch.redeliveries < snapshot.max_redeliveries;
    if redeliverable && backend.now().await? < record.deadline {
        return Ok(Next::Redeliver {
            queue_expires_at: record.deadline,
            span_id: span_ids.draw(),
        });
    }
    if !allows_retries(record) {
        return Ok(Next::Final);
    }
    let now = backend.now().await?;
    let lost = Outcome {
        code: OutcomeCode::ResponderLost.into(),
        ..Outcome::default()
    };
    Ok(next_after(
        record,
        &attempt.branch,
        attempt.attempt,
        &lost,
        now,
        draw,
    ))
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
