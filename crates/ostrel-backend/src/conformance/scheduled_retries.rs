//! What the record says about the retries a branch scheduled: for each, the attempt it will make, the Backend time
//! of the transition that scheduled it and the time it is due, in the order they were scheduled. A replay, a
//! redelivery and a final end schedule none, and a Broadcast keeps them per branch.

use std::time::Duration;

use ostrel_gateway_proto::identifiers::{AttemptRef, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, OutcomeCode};
use ostrel_values::Ts;

use super::move_identity::responder_in;

use super::broadcast::broadcast_to;
use super::move_identity::{
    ATTEMPT_TIMEOUT, BILLING, Passing, accepted, admitted, applied, branch_attempt,
    broadcast_running, running,
};
use super::retrying::{lost, number, of_unclaimed, queue_expired, timed_out};
use super::samples::{ATTEMPT_LEASE_TTL, dispatch_to, group, later, unicast_attempt};
use super::scenarios::{app_error, decided, ok_result, record_of};
use super::{BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend};
use crate::Backend;
use crate::types::{CollectRule, DispatchSpec, Next, ResolveReason, ScheduledRetry};

const QUEUE_FOR: Duration = Duration::from_secs(5);
const RETRY_AFTER: Duration = Duration::from_secs(2);

async fn scheduled_by<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: &CallId,
    branch: &AttemptRef,
) -> Result<Vec<ScheduledRetry>, ConformanceError> {
    Ok(record_of(backend, call_id)
        .await?
        .branches
        .into_iter()
        .find(|recorded| recorded.branch == branch.branch)
        .map_or_default(|recorded| recorded.scheduled_retries))
}

fn retry(attempt: u32, scheduled_at: Ts, due_at: Ts) -> ScheduledRetry {
    ScheduledRetry {
        attempt: number(attempt),
        scheduled_at,
        due_at,
    }
}

pub async fn f384_the_record_dates_each_retry_a_branch_scheduled_and_when_it_is_due<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_result_that_retries_is_dated_by_the_time_of_the_transition(factory).await?;
    a_loss_a_timeout_and_a_queue_expiry_that_retry_are_dated_the_same_way(factory).await?;
    two_retries_are_listed_in_the_order_they_were_scheduled(factory).await?;
    a_broadcast_keeps_the_retries_of_each_branch_apart(factory).await?;
    a_broadcast_that_backed_off_before_its_branches_existed_lists_that_retry_once_on_its_first_branch(
        factory,
    )
    .await
}

async fn a_result_that_retries_is_dated_by_the_time_of_the_transition<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, _whose, attempt) = running(&fixture, ExchangePattern::RequestResponse).await?;
    assert_eq!(
        scheduled_by(backend, &call.call_id, &attempt).await?,
        Vec::new(),
        "before any retry"
    );
    let mut time = Passing::new();
    time.on(&fixture).await?;
    let scheduled_at = backend.now().await?;
    let due_at = later(scheduled_at, RETRY_AFTER);
    accepted(
        backend
            .complete(&attempt, app_error(true), Next::RetryAt(due_at))
            .await?,
    )?;
    let expected = vec![retry(2, scheduled_at, due_at)];
    assert_eq!(
        scheduled_by(backend, &call.call_id, &attempt).await?,
        expected,
        "a result that retries"
    );
    time.on(&fixture).await?;
    accepted(
        backend
            .complete(&attempt, app_error(true), Next::RetryAt(due_at))
            .await?,
    )?;
    assert_eq!(
        scheduled_by(backend, &call.call_id, &attempt).await?,
        expected,
        "the same result sent again schedules nothing more"
    );
    Ok(())
}

async fn a_loss_a_timeout_and_a_queue_expiry_that_retry_are_dated_the_same_way<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, _whose, attempt) = running(&fixture, ExchangePattern::Channel).await?;
    let lease_ends = later(backend.now().await?, ATTEMPT_LEASE_TTL);
    fixture.clock().set(lease_ends)?;
    let due_at = later(lease_ends, RETRY_AFTER);
    applied(
        backend
            .resolve(lost(&attempt, Next::RetryAt(due_at)))
            .await?,
    )?;
    assert_eq!(
        scheduled_by(backend, &call.call_id, &attempt).await?,
        vec![retry(2, lease_ends, due_at)],
        "a lost lease"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, _whose, attempt) = running(&fixture, ExchangePattern::RequestResponse).await?;
    let timeout_at = later(backend.now().await?, ATTEMPT_TIMEOUT);
    fixture.clock().set(timeout_at)?;
    let due_at = later(timeout_at, RETRY_AFTER);
    applied(
        backend
            .resolve(timed_out(&attempt, Next::StopAndRetryAt(due_at)))
            .await?,
    )?;
    assert_eq!(
        scheduled_by(backend, &call.call_id, &attempt).await?,
        vec![retry(2, timeout_at, due_at)],
        "an attempt timeout that stops the attempt for a retry"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, whose) = admitted(&fixture, ExchangePattern::RequestStream, false).await?;
    let queue_expires_at = later(whose.admitted_at, QUEUE_FOR);
    backend
        .dispatch(
            &call.call_id,
            dispatch_to(&group(BILLING), queue_expires_at),
        )
        .await?;
    fixture.clock().set(queue_expires_at)?;
    let due_at = later(queue_expires_at, RETRY_AFTER);
    let first = unicast_attempt(call.call_id, 1);
    applied(
        backend
            .resolve(queue_expired(
                &first,
                OutcomeCode::NoResponders,
                Next::RetryAt(due_at),
            ))
            .await?,
    )?;
    assert_eq!(
        scheduled_by(backend, &call.call_id, &first).await?,
        vec![retry(2, queue_expires_at, due_at)],
        "a queue expiry no responder claimed"
    );
    Ok(())
}

async fn two_retries_are_listed_in_the_order_they_were_scheduled<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, whose) = admitted(&fixture, ExchangePattern::RequestStream, false).await?;
    let first_expires = later(whose.admitted_at, QUEUE_FOR);
    backend
        .dispatch(&call.call_id, dispatch_to(&group(BILLING), first_expires))
        .await?;
    fixture.clock().set(first_expires)?;
    let first_due = later(first_expires, RETRY_AFTER);
    let first = unicast_attempt(call.call_id, 1);
    applied(
        backend
            .resolve(queue_expired(
                &first,
                OutcomeCode::NoResponders,
                Next::RetryAt(first_due),
            ))
            .await?,
    )?;
    fixture.clock().set(first_due)?;
    let second_expires = later(first_due, QUEUE_FOR);
    backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                attempt: number(2),
                ..dispatch_to(&group(BILLING), second_expires)
            },
        )
        .await?;
    fixture.clock().set(second_expires)?;
    let second_due = later(second_expires, RETRY_AFTER);
    let second = unicast_attempt(call.call_id, 2);
    applied(
        backend
            .resolve(queue_expired(
                &second,
                OutcomeCode::NoResponders,
                Next::RetryAt(second_due),
            ))
            .await?,
    )?;
    assert_eq!(
        scheduled_by(backend, &call.call_id, &second).await?,
        vec![
            retry(2, first_expires, first_due),
            retry(3, second_expires, second_due)
        ],
        "two retries"
    );
    Ok(())
}

async fn a_broadcast_keeps_the_retries_of_each_branch_apart<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut time = Passing::new();
    let (call, _whose) = broadcast_running(&fixture, CollectRule::All, &mut time).await?;
    let (eu, us) = (
        branch_attempt(call.call_id, "eu"),
        branch_attempt(call.call_id, "us"),
    );
    time.on(&fixture).await?;
    let scheduled_at = backend.now().await?;
    let due_at = later(scheduled_at, RETRY_AFTER);
    accepted(
        backend
            .complete(&us, app_error(true), Next::RetryAt(due_at))
            .await?,
    )?;
    time.on(&fixture).await?;
    accepted(backend.complete(&eu, ok_result("eu"), Next::Final).await?)?;
    assert_eq!(
        scheduled_by(backend, &call.call_id, &us).await?,
        vec![retry(2, scheduled_at, due_at)],
        "the branch that retried"
    );
    assert_eq!(
        scheduled_by(backend, &call.call_id, &eu).await?,
        Vec::new(),
        "the branch that ended"
    );
    Ok(())
}

async fn a_broadcast_that_backed_off_before_its_branches_existed_lists_that_retry_once_on_its_first_branch<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut time = Passing::new();
    let (call, _whose) = admitted(&fixture, ExchangePattern::StreamRequest, true).await?;
    for name in ["eu", "us"] {
        responder_in(backend, name, name).await?;
    }
    time.on(&fixture).await?;
    let scheduled_at = backend.now().await?;
    let due_at = later(scheduled_at, RETRY_AFTER);
    applied(
        backend
            .resolve(of_unclaimed(
                ResolveReason::Fail {
                    outcome: decided(OutcomeCode::Unavailable, ""),
                },
                call.call_id,
                1,
                Next::RetryAt(due_at),
            ))
            .await?,
    )?;
    fixture.clock().set(due_at)?;
    applied(
        backend
            .dispatch(
                &call.call_id,
                DispatchSpec {
                    attempt: number(2),
                    ..broadcast_to(
                        &["eu", "us"],
                        Some(CollectRule::All),
                        later(due_at, QUEUE_FOR),
                    )
                },
            )
            .await?,
    )?;
    let retries_of = |name: &'static str| {
        let call_id = call.call_id;
        async move { scheduled_by(backend, &call_id, &branch_attempt(call_id, name)).await }
    };
    assert_eq!(
        retries_of("eu").await?,
        vec![retry(2, scheduled_at, due_at)],
        "the retry of the Broadcast as a whole is listed on its first branch"
    );
    assert_eq!(
        retries_of("us").await?,
        Vec::new(),
        "and on no other branch, so that the call lists it once"
    );
    Ok(())
}
