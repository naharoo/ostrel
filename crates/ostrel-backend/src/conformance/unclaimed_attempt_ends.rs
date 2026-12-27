//! What the record says about an attempt that left the queue with nobody having claimed it: when its invocation
//! was queued and, if it ended, when and with what outcome. An attempt a responder claimed says nothing here: its
//! own record dates it.

use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{AttemptNumber, CallId, GroupName};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, OutcomeCode};
use ostrel_values::Ts;

use super::broadcast::{broadcast_to, retry_branch};
use super::move_identity::{
    ATTEMPT_TIMEOUT, Passing, accepted, admitted, applied, branch_attempt, moved_by_cancel,
    responder_in,
};
use super::reselection::{first_attempt, first_expiry, queued_for, reselect};
use super::retrying::{
    by_id, cancel_request, claim_one, dispatch_attempt, number, plain_call, queue_expired,
    register_responder, timed_out, timed_out_for_retry,
};
use super::samples::{ATTEMPT_LEASE_TTL, attempt_span_id, dispatch_to, group, later};
use super::scenarios::{ok_result, record_of};
use super::{BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend};
use crate::Backend;
use crate::types::{CollectRule, DispatchSpec, DispatchedAttempt, Next, ResolveReason, Target};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

use super::fixture::conformance_start;
use super::retrying::of_call;
use super::samples::new_call;

const QUEUE_FOR: Duration = Duration::from_secs(5);
const RETRY_AFTER: Duration = Duration::from_secs(2);

/// What the record keeps of each attempt dispatched to the branch: its number, when it was queued and how it ended
/// unclaimed.
type Dispatched = Vec<(
    AttemptNumber,
    Ts,
    Option<(Ts, OutcomeCode, Executed, Option<GroupName>)>,
)>;

async fn dispatched_of<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: &CallId,
    branch: &ostrel_gateway_proto::identifiers::Branch,
) -> Result<Dispatched, ConformanceError> {
    let record = record_of(backend, call_id).await?;
    Ok(record
        .branches
        .into_iter()
        .find(|recorded| &recorded.branch == branch)
        .map_or_default(|recorded| recorded.dispatched)
        .into_iter()
        .map(
            |DispatchedAttempt {
                 attempt,
                 queued_at,
                 unclaimed_end,
                 ..
             }| {
                (
                    attempt,
                    queued_at,
                    unclaimed_end.map(|end| {
                        (
                            end.at,
                            end.outcome.code(),
                            end.outcome.executed(),
                            end.group,
                        )
                    }),
                )
            },
        )
        .collect())
}

pub async fn f386_the_record_dates_the_queueing_of_each_attempt_and_the_end_of_one_nobody_claimed<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_queue_expiry_that_retries_ends_the_attempt_and_the_retry_is_queued_later(factory).await?;
    a_queue_expiry_that_ends_the_call_ends_the_attempt(factory).await?;
    a_cancel_of_a_queued_call_ends_its_attempt(factory).await?;
    a_claimed_attempt_has_no_unclaimed_end(factory).await?;
    a_cancel_that_stops_a_live_attempt_ends_the_retry_queued_behind_it(factory).await?;
    a_cancel_of_a_broadcast_ends_the_queued_attempt_of_each_branch(factory).await?;
    a_cancel_of_a_call_in_the_unassigned_queue_ends_its_attempt_for_no_group(factory).await?;
    a_result_that_wins_a_branch_ends_the_retry_waiting_unclaimed_behind_it_as_cancelled(factory)
        .await?;
    the_deadline_of_a_queued_call_ends_its_attempt(factory).await?;
    a_collect_policy_that_is_satisfied_ends_the_branch_still_queued_as_cancelled(factory).await?;
    a_reselection_keeps_the_time_the_invocation_was_queued_and_ends_nothing(factory).await
}

async fn a_queue_expiry_that_retries_ends_the_attempt_and_the_retry_is_queued_later<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = plain_call(backend).await?;
    backend.admit(call.clone()).await?;
    register_responder(backend, "responder-session", &call).await?;
    let queued_at = backend.now().await?;
    let expires_at = later(queued_at, QUEUE_FOR);
    applied(
        backend
            .dispatch(&call.call_id, dispatch_attempt(1, expires_at))
            .await?,
    )?;
    let branch = ostrel_gateway_proto::identifiers::Branch::Unicast;
    assert_eq!(
        dispatched_of(backend, &call.call_id, &branch).await?,
        vec![(number(1), queued_at, None)],
        "queued and waiting"
    );

    fixture.clock().set(expires_at)?;
    let due_at = later(expires_at, RETRY_AFTER);
    applied(
        backend
            .resolve(queue_expired(
                &super::samples::unicast_attempt(call.call_id, 1),
                OutcomeCode::NoResponders,
                Next::RetryAt(due_at),
            ))
            .await?,
    )?;
    assert_eq!(
        dispatched_of(backend, &call.call_id, &branch).await?,
        vec![(
            number(1),
            queued_at,
            Some((
                expires_at,
                OutcomeCode::NoResponders,
                Executed::Unspecified,
                Some(group(super::scenarios::GROUP))
            ))
        )],
        "the queue expiry ended the attempt unclaimed and the call backs off"
    );

    fixture.clock().set(due_at)?;
    let second_expires_at = later(due_at, QUEUE_FOR);
    applied(
        backend
            .dispatch(&call.call_id, dispatch_attempt(2, second_expires_at))
            .await?,
    )?;
    assert_eq!(
        dispatched_of(backend, &call.call_id, &branch).await?,
        vec![
            (
                number(1),
                queued_at,
                Some((
                    expires_at,
                    OutcomeCode::NoResponders,
                    Executed::Unspecified,
                    Some(group(super::scenarios::GROUP))
                ))
            ),
            (number(2), due_at, None)
        ],
        "the retry is queued when it is dispatched"
    );
    Ok(())
}

async fn a_queue_expiry_that_ends_the_call_ends_the_attempt<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = plain_call(backend).await?;
    backend.admit(call.clone()).await?;
    register_responder(backend, "responder-session", &call).await?;
    let queued_at = backend.now().await?;
    let expires_at = later(queued_at, QUEUE_FOR);
    applied(
        backend
            .dispatch(&call.call_id, dispatch_attempt(1, expires_at))
            .await?,
    )?;
    fixture.clock().set(expires_at)?;
    applied(
        backend
            .resolve(queue_expired(
                &super::samples::unicast_attempt(call.call_id, 1),
                OutcomeCode::NoResponders,
                Next::Final,
            ))
            .await?,
    )?;
    assert_eq!(
        dispatched_of(
            backend,
            &call.call_id,
            &ostrel_gateway_proto::identifiers::Branch::Unicast
        )
        .await?,
        vec![(
            number(1),
            queued_at,
            Some((
                expires_at,
                OutcomeCode::NoResponders,
                Executed::No,
                Some(group(super::scenarios::GROUP))
            ))
        )]
    );
    Ok(())
}

async fn a_cancel_of_a_queued_call_ends_its_attempt<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = plain_call(backend).await?;
    backend.admit(call.clone()).await?;
    register_responder(backend, "responder-session", &call).await?;
    let queued_at = backend.now().await?;
    applied(
        backend
            .dispatch(
                &call.call_id,
                dispatch_attempt(1, later(queued_at, QUEUE_FOR)),
            )
            .await?,
    )?;
    let cancelled_at = later(queued_at, Duration::from_secs(1));
    fixture.clock().set(cancelled_at)?;
    moved_by_cancel(
        backend
            .cancel(by_id(call.call_id), cancel_request())
            .await?,
    )?;
    assert_eq!(
        dispatched_of(
            backend,
            &call.call_id,
            &ostrel_gateway_proto::identifiers::Branch::Unicast
        )
        .await?,
        vec![(
            number(1),
            queued_at,
            Some((
                cancelled_at,
                OutcomeCode::Cancelled,
                Executed::No,
                Some(group(super::scenarios::GROUP))
            ))
        )]
    );
    Ok(())
}

async fn a_claimed_attempt_has_no_unclaimed_end<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = plain_call(backend).await?;
    backend.admit(call.clone()).await?;
    let responder = register_responder(backend, "responder-session", &call).await?;
    let queued_at = backend.now().await?;
    applied(
        backend
            .dispatch(
                &call.call_id,
                dispatch_to(&group(super::scenarios::GROUP), later(queued_at, QUEUE_FOR)),
            )
            .await?,
    )?;
    let claimed_at = later(queued_at, Duration::from_secs(1));
    fixture.clock().set(claimed_at)?;
    claim_one(backend, &responder, "claim", ATTEMPT_LEASE_TTL).await?;
    let attempt = super::samples::unicast_attempt(call.call_id, 1);
    let branch = ostrel_gateway_proto::identifiers::Branch::Unicast;
    assert_eq!(
        dispatched_of(backend, &call.call_id, &branch).await?,
        vec![(number(1), queued_at, None)],
        "claimed"
    );
    fixture
        .clock()
        .set(later(claimed_at, Duration::from_secs(1)))?;
    backend
        .complete(&attempt, ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        dispatched_of(backend, &call.call_id, &branch).await?,
        vec![(number(1), queued_at, None)],
        "completed"
    );
    Ok(())
}

async fn a_cancel_that_stops_a_live_attempt_ends_the_retry_queued_behind_it<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = plain_call(backend).await?;
    let stopped = timed_out_for_retry(
        &fixture,
        call,
        Duration::from_secs(30),
        Duration::from_secs(600),
        RETRY_AFTER,
    )
    .await?;
    stopped.second_attempt_queued(&fixture).await?;
    let queued_at = backend.now().await?;
    let cancelled_at = later(queued_at, Duration::from_secs(1));
    fixture.clock().set(cancelled_at)?;
    moved_by_cancel(
        backend
            .cancel(by_id(stopped.call_id()), cancel_request())
            .await?,
    )?;
    let dispatched = dispatched_of(
        backend,
        &stopped.call_id(),
        &ostrel_gateway_proto::identifiers::Branch::Unicast,
    )
    .await?;
    assert_eq!(
        dispatched.get(1),
        Some(&(
            number(2),
            queued_at,
            Some((
                cancelled_at,
                OutcomeCode::Cancelled,
                Executed::No,
                Some(group(super::scenarios::GROUP))
            ))
        )),
        "the retry queued behind the attempt that is stopping"
    );
    assert_eq!(
        dispatched.first().map(|first| first.2.clone()),
        Some(None),
        "the claimed attempt that is stopping"
    );
    Ok(())
}

async fn a_cancel_of_a_broadcast_ends_the_queued_attempt_of_each_branch<F: BackendFactory>(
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
    let queued_at = backend.now().await?;
    applied(
        backend
            .dispatch(
                &call.call_id,
                broadcast_to(&["eu", "us"], Some(CollectRule::All), call.deadline()),
            )
            .await?,
    )?;
    time.on(&fixture).await?;
    let cancelled_at = backend.now().await?;
    moved_by_cancel(
        backend
            .cancel(by_id(call.call_id), cancel_request())
            .await?,
    )?;
    for name in ["eu", "us"] {
        assert_eq!(
            dispatched_of(
                backend,
                &call.call_id,
                &ostrel_gateway_proto::identifiers::Branch::Group(group(name))
            )
            .await?,
            vec![(
                number(1),
                queued_at,
                Some((
                    cancelled_at,
                    OutcomeCode::Cancelled,
                    Executed::No,
                    Some(group(name))
                ))
            )],
            "the branch {name}"
        );
    }
    Ok(())
}

async fn a_cancel_of_a_call_in_the_unassigned_queue_ends_its_attempt_for_no_group<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = plain_call(backend).await?;
    backend.admit(call.clone()).await?;
    register_responder(backend, "responder-session", &call).await?;
    let queued_at = backend.now().await?;
    applied(
        backend
            .dispatch(
                &call.call_id,
                DispatchSpec {
                    target: Target::Unassigned {
                        allowed_groups: None,
                        span_id: attempt_span_id(),
                    },
                    ..dispatch_attempt(1, later(queued_at, QUEUE_FOR))
                },
            )
            .await?,
    )?;
    let cancelled_at = later(queued_at, Duration::from_secs(1));
    fixture.clock().set(cancelled_at)?;
    moved_by_cancel(
        backend
            .cancel(by_id(call.call_id), cancel_request())
            .await?,
    )?;
    assert_eq!(
        dispatched_of(
            backend,
            &call.call_id,
            &ostrel_gateway_proto::identifiers::Branch::Unicast
        )
        .await?,
        vec![(
            number(1),
            queued_at,
            Some((cancelled_at, OutcomeCode::Cancelled, Executed::No, None))
        )]
    );
    Ok(())
}

async fn a_result_that_wins_a_branch_ends_the_retry_waiting_unclaimed_behind_it_as_cancelled<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut time = Passing::new();
    let (call, _whose) = admitted(&fixture, ExchangePattern::StreamRequest, true).await?;
    let eu = responder_in(backend, "eu", "eu").await?;
    let us = responder_in(backend, "us", "us").await?;
    time.on(&fixture).await?;
    applied(
        backend
            .dispatch(
                &call.call_id,
                broadcast_to(&["eu", "us"], Some(CollectRule::All), call.deadline()),
            )
            .await?,
    )?;
    time.on(&fixture).await?;
    claim_one(backend, &eu, "claim-eu", ATTEMPT_LEASE_TTL).await?;
    claim_one(backend, &us, "claim-us", ATTEMPT_LEASE_TTL).await?;
    let first_us = branch_attempt(call.call_id, "us");
    fixture
        .clock()
        .set(later(backend.now().await?, ATTEMPT_TIMEOUT))?;
    let retry_at = later(backend.now().await?, RETRY_AFTER);
    applied(
        backend
            .resolve(timed_out(&first_us, Next::StopAndRetryAt(retry_at)))
            .await?,
    )?;
    fixture.clock().set(retry_at)?;
    applied(
        backend
            .dispatch(
                &call.call_id,
                retry_branch("us", 2, later(retry_at, Duration::from_secs(30))),
            )
            .await?,
    )?;
    let won_at = later(retry_at, Duration::from_secs(1));
    fixture.clock().set(won_at)?;
    accepted(
        backend
            .complete(&first_us, ok_result("late"), Next::Final)
            .await?,
    )?;

    let dispatched = dispatched_of(
        backend,
        &call.call_id,
        &ostrel_gateway_proto::identifiers::Branch::Group(group("us")),
    )
    .await?;
    assert_eq!(
        dispatched.get(1),
        Some(&(
            number(2),
            retry_at,
            Some((
                won_at,
                OutcomeCode::Cancelled,
                Executed::No,
                Some(group("us"))
            ))
        )),
        "the retry nobody claimed ends cancelled, not with the outcome of the result that won"
    );
    assert_eq!(
        dispatched.first().map(|first| first.2.clone()),
        Some(None),
        "the claimed attempt that the result answered"
    );
    Ok(())
}

async fn the_deadline_of_a_queued_call_ends_its_attempt<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let queued_at = conformance_start();
    let call = crate::types::NewCall {
        timeout: Duration::from_secs(10),
        ..new_call(
            &super::samples::op("acme.orders.v1.Orders/Create"),
            queued_at,
        )
    };
    backend.admit(call.clone()).await?;
    register_responder(backend, "responder-session", &call).await?;
    applied(
        backend
            .dispatch(
                &call.call_id,
                dispatch_attempt(1, later(queued_at, Duration::from_secs(60))),
            )
            .await?,
    )?;
    fixture.clock().set(call.deadline())?;
    applied(
        backend
            .resolve(of_call(ResolveReason::Deadline, call.call_id, Next::Final))
            .await?,
    )?;
    assert_eq!(
        dispatched_of(
            backend,
            &call.call_id,
            &ostrel_gateway_proto::identifiers::Branch::Unicast
        )
        .await?,
        vec![(
            number(1),
            queued_at,
            Some((
                call.deadline(),
                OutcomeCode::DeadlineExceeded,
                Executed::No,
                Some(group(super::scenarios::GROUP))
            ))
        )]
    );
    Ok(())
}

async fn a_collect_policy_that_is_satisfied_ends_the_branch_still_queued_as_cancelled<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut time = Passing::new();
    let (call, _whose) = admitted(&fixture, ExchangePattern::StreamRequest, true).await?;
    let eu = responder_in(backend, "eu", "eu").await?;
    responder_in(backend, "us", "us").await?;
    time.on(&fixture).await?;
    let queued_at = backend.now().await?;
    applied(
        backend
            .dispatch(
                &call.call_id,
                broadcast_to(&["eu", "us"], Some(CollectRule::FirstOk), call.deadline()),
            )
            .await?,
    )?;
    time.on(&fixture).await?;
    claim_one(backend, &eu, "claim-eu", ATTEMPT_LEASE_TTL).await?;
    time.on(&fixture).await?;
    let satisfied_at = backend.now().await?;
    accepted(
        backend
            .complete(
                &branch_attempt(call.call_id, "eu"),
                ok_result("eu"),
                Next::Final,
            )
            .await?,
    )?;
    assert_eq!(
        dispatched_of(
            backend,
            &call.call_id,
            &ostrel_gateway_proto::identifiers::Branch::Group(group("us"))
        )
        .await?,
        vec![(
            number(1),
            queued_at,
            Some((
                satisfied_at,
                OutcomeCode::Cancelled,
                Executed::No,
                Some(group("us"))
            ))
        )],
        "the branch nobody claimed, stopped by the Collect Policy"
    );
    Ok(())
}

async fn a_reselection_keeps_the_time_the_invocation_was_queued_and_ends_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, _registrations) = queued_for(backend, "alpha", &["alpha", "beta"]).await?;
    let queued_at = backend.now().await?;
    fixture.clock().set(first_expiry())?;
    applied(
        backend
            .resolve(reselect(
                first_attempt(call.call_id),
                "beta",
                later(first_expiry(), QUEUE_FOR),
            ))
            .await?,
    )?;
    assert_eq!(
        dispatched_of(
            backend,
            &call.call_id,
            &ostrel_gateway_proto::identifiers::Branch::Unicast
        )
        .await?,
        vec![(number(1), queued_at, None)],
        "still the one attempt, queued when it first was, ending nothing"
    );
    Ok(())
}
