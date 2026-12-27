//! What a continuation does when its answer is lost and it is sent again, and which continuations a transition
//! refuses.

use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use ostrel_values::Ts;

use super::retrying::{
    SHORT_LEASE, accepted, attempt_moved, branch_of, claim_one, claimed_of, dispatch_attempt, fail,
    led_to_by, lost, made_again, number, of_attempt, of_call, plain_call, queue_expired,
    register_responder, retry_due_of, run_leased, standing, timed_out, wait_expired,
};
use super::samples::{
    ATTEMPT_LEASE_TTL, dispatch_to, group, later, redelivery_until, unicast_attempt,
};
use super::scenarios::Running;
use super::scenarios::{GROUP, app_error, attempt_outcome, record_of, with_declared_error};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::types::{
    AttemptPhase, CallState, Completion, ExpiryKind, LedTo, Next, Resolve, ResolveReason,
    Transition,
};
use crate::{Backend, BackendError};

const BACKOFF: Duration = Duration::from_secs(2);

fn retry_at() -> Ts {
    later(conformance_start(), BACKOFF)
}

fn retryable_error_ended() -> Outcome {
    with_declared_error(attempt_outcome(OutcomeCode::AppError, Executed::No), true)
}

pub async fn f159_a_continuation_whose_answer_was_lost_and_is_sent_again_takes_effect_once<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_retry_sent_again(factory).await?;
    a_redelivery_sent_again(factory).await?;
    a_resolution_sent_again(
        factory,
        redelivering_lost_lease,
        (CallState::Queued, 2, 0, 1),
    )
    .await?;
    a_resolution_sent_again(factory, retrying_timeout, (CallState::Backoff, 2, 1, 0)).await?;
    a_queue_expiry_and_a_retry_due_dispatch_sent_again(factory).await
}

async fn a_retry_sent_again<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run_leased(&fixture, plain_call(backend).await?, SHORT_LEASE).await?;
    fixture.faults().duplicate(1);
    assert_eq!(
        backend
            .complete(
                &running.attempt(),
                app_error(true),
                Next::RetryAt(retry_at())
            )
            .await?,
        accepted(
            false,
            led_to_by(
                made_again(
                    CallState::Backoff,
                    None,
                    vec![attempt_moved(
                        &running.attempt(),
                        AttemptPhase::Ended,
                        AttemptPhase::Ended,
                        Some(retryable_error_ended())
                    )]
                ),
                LedTo::Retry {
                    outcome: retryable_error_ended(),
                    attempt: number(2),
                    at: retry_at()
                }
            )
        ),
        "a retry whose answer was lost and which was sent again reports a replay"
    );
    assert_eq!(
        standing(&branch_of(backend, &running.call_id()).await?),
        (CallState::Backoff, 2, 1, 0, None, None),
        "one BACKOFF and one retry were made"
    );
    fixture.clock().set(retry_at())?;
    assert_eq!(
        claimed_of(backend, ExpiryKind::RetryDue).await?,
        retry_due_of(running.call_id()),
        "one RetryDue entry exists"
    );
    Ok(())
}

async fn a_redelivery_sent_again<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run_leased(&fixture, plain_call(backend).await?, SHORT_LEASE).await?;
    fixture.faults().duplicate(1);
    assert_eq!(
        backend
            .complete(
                &running.attempt(),
                app_error(true),
                redelivery_until(running.call.deadline())
            )
            .await?,
        accepted(
            false,
            led_to_by(
                made_again(
                    CallState::Queued,
                    None,
                    vec![attempt_moved(
                        &running.attempt(),
                        AttemptPhase::Ended,
                        AttemptPhase::Ended,
                        Some(retryable_error_ended())
                    )]
                ),
                LedTo::Redelivery {
                    group: group(GROUP)
                }
            )
        ),
        "a redelivery whose answer was lost and which was sent again reports a replay"
    );
    assert_eq!(
        standing(&branch_of(backend, &running.call_id()).await?),
        (CallState::Queued, 2, 0, 1, None, None),
        "one redelivery was made"
    );
    let next = claim_one(backend, &running.responder, "next", ATTEMPT_LEASE_TTL).await?;
    assert_eq!(
        next.map(|invocation| invocation.attempt_ref),
        Some(unicast_attempt(running.call_id(), 2))
    );
    assert_eq!(
        claim_one(backend, &running.responder, "no-more", ATTEMPT_LEASE_TTL).await?,
        None,
        "one invocation was queued, not two"
    );
    Ok(())
}

fn redelivering_lost_lease(running: &Running, _now: Ts) -> Resolve {
    lost(
        &running.attempt(),
        redelivery_until(running.call.deadline()),
    )
}

fn retrying_timeout(running: &Running, now: Ts) -> Resolve {
    timed_out(&running.attempt(), Next::StopAndRetryAt(now))
}

/// A resolution that redelivers or retries, executed twice, and the state, current attempt, retries and
/// redeliveries it leaves.
async fn a_resolution_sent_again<F: BackendFactory>(
    factory: &F,
    resolution: fn(&Running, Ts) -> Resolve,
    (entered, current, retries, redeliveries): (CallState, u32, u32, u32),
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut call = plain_call(backend).await?;
    if let Some(policy) = call.record.policy.as_mut() {
        policy.attempt_timeout_ms = Some(1_000);
    }
    let running = run_leased(&fixture, call, SHORT_LEASE).await?;
    let lease_ends = later(conformance_start(), SHORT_LEASE);
    fixture.clock().set(lease_ends)?;
    let resolve = resolution(&running, lease_ends);
    fixture.faults().duplicate(1);
    assert_eq!(
        backend.resolve(resolve).await?,
        Transition::Stale,
        "a resolution sent again after its answer was lost finds its precondition gone: stale"
    );
    assert_eq!(
        standing(&branch_of(backend, &running.call_id()).await?),
        (entered, current, retries, redeliveries, None, None),
        "it took effect once"
    );
    Ok(())
}

async fn a_queue_expiry_and_a_retry_due_dispatch_sent_again<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = plain_call(backend).await?;
    backend.admit(call.clone()).await?;
    let expiry = later(conformance_start(), Duration::from_secs(5));
    backend
        .dispatch(&call.call_id, dispatch_to(&group(GROUP), expiry))
        .await?;
    fixture.clock().set(expiry)?;
    fixture.faults().duplicate(1);
    assert_eq!(
        backend
            .resolve(queue_expired(
                &unicast_attempt(call.call_id, 1),
                OutcomeCode::NoResponders,
                Next::RetryAt(later(expiry, BACKOFF))
            ))
            .await?,
        Transition::Stale,
        "a queue expiry with a retry sent again is stale"
    );
    assert_eq!(
        standing(&branch_of(backend, &call.call_id).await?),
        (CallState::Backoff, 2, 1, 0, None, None),
        "the queue expiry made one BACKOFF"
    );

    fixture.clock().set(later(expiry, BACKOFF))?;
    let responder = register_responder(backend, "responder-session", &call).await?;
    fixture.faults().duplicate(1);
    assert_eq!(
        backend
            .dispatch(&call.call_id, dispatch_attempt(2, call.deadline()))
            .await?,
        Transition::Stale,
        "a RetryDue dispatch executed twice finds the call queued the second time"
    );
    assert_eq!(
        standing(&branch_of(backend, &call.call_id).await?),
        (CallState::Queued, 2, 1, 0, None, None),
        "attempt 2 was dispatched once"
    );
    let claimed = claim_one(backend, &responder, "once", ATTEMPT_LEASE_TTL).await?;
    assert_eq!(
        claimed.map(|invocation| invocation.attempt_ref),
        Some(unicast_attempt(call.call_id, 2))
    );
    assert_eq!(
        claim_one(backend, &responder, "twice", ATTEMPT_LEASE_TTL).await?,
        None,
        "one invocation was queued"
    );
    Ok(())
}

async fn assert_invalid<B: Backend>(
    backend: &super::FaultyBackend<B>,
    call_id: ostrel_gateway_proto::identifiers::CallId,
    what: &str,
    resolve: Resolve,
) -> Result<(), ConformanceError> {
    let before = record_of(backend, &call_id).await?;
    let refused = backend.resolve(resolve).await;
    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "{what} is invalid: {refused:?}"
    );
    assert_eq!(
        record_of(backend, &call_id).await?,
        before,
        "{what} changes nothing"
    );
    Ok(())
}

pub async fn f161_a_continuation_a_transition_does_not_take_is_invalid_or_stale<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run_leased(&fixture, plain_call(backend).await?, SHORT_LEASE).await?;
    let call_id = running.call_id();
    let attempt = running.attempt();
    let at = later(conformance_start(), BACKOFF);
    let redeliver = redelivery_until(running.call.deadline());

    let before = record_of(backend, &call_id).await?;
    let completed = backend
        .complete(&attempt, app_error(true), Next::StopAndRetryAt(at))
        .await;
    assert!(
        matches!(completed, Err(BackendError::Invalid { .. })),
        "a result ends its attempt, so a continuation that keeps it live is invalid: {completed:?}"
    );
    assert_eq!(record_of(backend, &call_id).await?, before);

    let refused = [
        (
            "a queue expiry with a redelivery",
            of_attempt(
                ResolveReason::QueueExpired {
                    outcome: super::scenarios::decided(OutcomeCode::NoResponders, ""),
                },
                &attempt,
                redeliver.clone(),
            ),
        ),
        (
            "a wait expiry with a redelivery",
            wait_expired(call_id, redeliver.clone()),
        ),
        (
            "a failure of the call with a redelivery",
            of_call(
                fail(OutcomeCode::NoResponders, ""),
                call_id,
                redeliver.clone(),
            ),
        ),
        (
            "a failure of the call that stops it for a retry",
            of_call(
                fail(OutcomeCode::NoResponders, ""),
                call_id,
                Next::StopAndRetryAt(at),
            ),
        ),
        (
            "an attempt timeout with a plain retry",
            timed_out(&attempt, Next::RetryAt(at)),
        ),
        (
            "a missed progress report with a redelivery",
            of_attempt(ResolveReason::ProgressMissed, &attempt, redeliver.clone()),
        ),
        (
            "an ended stop grace with a retry",
            of_attempt(ResolveReason::StopGraceExpired, &attempt, Next::RetryAt(at)),
        ),
        (
            "the deadline with a retry",
            of_call(ResolveReason::Deadline, call_id, Next::RetryAt(at)),
        ),
    ];
    for (what, resolve) in refused {
        assert_invalid(backend, call_id, what, resolve).await?;
    }

    assert_eq!(
        backend
            .resolve(of_call(
                fail(OutcomeCode::NoResponders, ""),
                call_id,
                Next::RetryAt(at)
            ))
            .await?,
        Transition::Stale,
        "a pre-claim retry of a call whose attempt is running is stale"
    );
    assert_eq!(record_of(backend, &call_id).await?, before);

    let completion = backend
        .complete(
            &attempt,
            super::scenarios::ok_result("done"),
            Next::RetryAt(at),
        )
        .await?;
    assert!(
        matches!(completion, Completion::Accepted { is_final: true, .. }),
        "a winning result is final whatever continuation came with it: {completion:?}"
    );
    Ok(())
}
