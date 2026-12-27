//! `call_status`: what a party waiting on a call reads of it. It is the projection of the call's record at every
//! state, and it carries the facts a wait needs without the rest of the record.

use ostrel_gateway_proto::identifiers::CallId;
use crate::conformance::samples::SampleDeadline as _;
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode;
use ostrel_values::Ts;

use super::broadcast::retry_branch;
use super::move_identity::{
    Passing, accepted, admitted, applied, branch_attempt, broadcast_running, responder_in,
};
use super::progress::{claimed_on, report};
use super::retrying::{by_id, cancel_request, lost};
use super::samples::{
    ATTEMPT_LEASE_TTL, CALL_TIMEOUT, claim_request, dispatch_to, group, later, new_call, op,
    redelivery_until,
};
use super::scenarios::GROUP as GROUP_NAME;
use super::scenarios::{app_error, ok_result, record_of, run};
use super::{BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, StatusFact};
use crate::Backend;
use crate::types::{CallState, CallStatus, CollectRule, Next, StatusPolicy, UnicastStatus};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

fn timeout_ms() -> u64 {
    u64::try_from(CALL_TIMEOUT.as_millis()).unwrap_or(u64::MAX)
}

async fn status_of<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: &CallId,
) -> Result<CallStatus, ConformanceError> {
    backend
        .call_status(call_id)
        .await?
        .ok_or(ConformanceError::Setup {
            what: "the call has a status",
        })
}

/// The status is exactly what the record projects to, at the state `what` names.
async fn assert_status_is_the_projection<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: &CallId,
    what: &str,
) -> Result<CallStatus, ConformanceError> {
    let record = record_of(backend, call_id).await?;
    let status = status_of(backend, call_id).await?;
    assert_eq!(status, CallStatus::of_record(&record), "{what}");
    Ok(status)
}

pub async fn f455_the_status_of_an_unknown_call_is_none_and_of_an_admitted_call_carries_the_facts_of_a_wait<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    assert_eq!(
        backend.call_status(&CallId::generate()).await?,
        None,
        "a call nobody admitted has no status"
    );

    let operation = op("acme.orders.v1.Orders/Create");
    let mut call = new_call(&operation, backend.now().await?);
    call.record
        .policy
        .as_mut()
        .ok_or(ConformanceError::Setup {
            what: "the sample call has a policy",
        })?
        .encrypt_payloads = true;
    backend.admit(call.clone()).await?;

    assert_eq!(
        status_of(backend, &call.call_id).await?,
        CallStatus {
            op_id: operation.to_string(),
            tenant: "tenant-a".to_owned(),
            policy: Some(StatusPolicy {
                dispatch: Dispatch::Unicast.into(),
                timeout_ms: timeout_ms(),
                encrypt_payloads: true,
            }),
            state: CallState::Admitted,
            deadline: call.deadline(),
            cancel_requested: false,
            progress: None,
            outcome: None,
            unicast: Some(UnicastStatus {
                pending_outcome: None
            }),
            decided_outcome: None,
            attempts: 0,
        },
        "an admitted call: its op, tenant, the policy's dispatch, timeout and encryption, its state and deadline, and nothing yet decided"
    );
    Ok(())
}

pub async fn f456_the_status_is_the_projection_of_the_record_at_every_state_a_unicast_call_has<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_call_that_waits_and_one_that_is_queued_and_not_claimed(factory).await?;
    a_call_that_is_queued_and_then_claimed(factory).await?;
    a_retry_that_is_scheduled_and_a_redelivery(factory).await?;
    a_completed_call_keeps_its_outcome(factory).await?;
    a_cancel_that_stops_an_attempt_is_pending_and_requested(factory).await
}

async fn a_call_that_waits_and_one_that_is_queued_and_not_claimed<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let operation = op("acme.orders.v1.Orders/Create");
    let waiting = new_call(&operation, backend.now().await?);
    backend.admit(waiting.clone()).await?;
    let until = later(backend.now().await?, ATTEMPT_LEASE_TTL);
    backend.wait_one(&waiting.call_id, until, None).await?;
    let status =
        assert_status_is_the_projection(backend, &waiting.call_id, "a call that waits").await?;
    assert_eq!(
        (status.state, status.attempts),
        (CallState::Waiting, 0),
        "a waiting call has not been dispatched, so it has no attempt"
    );

    let queued = new_call(&operation, backend.now().await?);
    backend.admit(queued.clone()).await?;
    backend
        .dispatch(
            &queued.call_id,
            dispatch_to(&group(GROUP_NAME), queued.deadline()),
        )
        .await?;
    let status =
        assert_status_is_the_projection(backend, &queued.call_id, "a call queued and not claimed")
            .await?;
    assert_eq!(
        (status.state, status.attempts),
        (CallState::Queued, 1),
        "a queued call is on its first attempt, which no Responder holds yet"
    );
    Ok(())
}

async fn a_call_that_is_queued_and_then_claimed<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        new_call(&op("acme.orders.v1.Orders/Create"), backend.now().await?),
    )
    .await?;
    let id = running.call_id();
    let status =
        assert_status_is_the_projection(backend, &id, "a call whose first attempt is claimed")
            .await?;
    assert_eq!(
        (status.state, status.attempts, status.outcome),
        (CallState::Running, 1, None),
        "it runs, and its first attempt counts"
    );

    let reported = fixture.clock().advance(std::time::Duration::from_secs(1))?;
    backend
        .progress(&[report(
            claimed_on(&running.attempt(), running.responder.node_id),
            40,
        )])
        .await?;
    let status =
        assert_status_is_the_projection(backend, &id, "a call that reported progress").await?;
    assert_eq!(
        status
            .progress
            .map(|progress| (progress.percent, progress.message, progress.at)),
        Some((Some(40), "40% done".to_owned(), Some(reported.into()))),
        "the report with the Backend time it was recorded at"
    );
    Ok(())
}

async fn a_retry_that_is_scheduled_and_a_redelivery<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        new_call(&op("acme.orders.v1.Orders/Create"), backend.now().await?),
    )
    .await?;
    let id = running.call_id();
    let due_at = later(backend.now().await?, ATTEMPT_LEASE_TTL);
    accepted(
        backend
            .complete(&running.attempt(), app_error(true), Next::RetryAt(due_at))
            .await?,
    )?;
    let status = assert_status_is_the_projection(backend, &id, "a call that backs off").await?;
    assert_eq!(
        (status.state, status.attempts),
        (CallState::Backoff, 1),
        "a retry that is scheduled and not dispatched is not an attempt"
    );

    let redelivered = run(
        &fixture,
        new_call(&op("acme.orders.v1.Orders/Create"), backend.now().await?),
    )
    .await?;
    let redelivered_id = redelivered.call_id();
    fixture
        .clock()
        .set(later(backend.now().await?, ATTEMPT_LEASE_TTL))?;
    let queue_until = later(backend.now().await?, CALL_TIMEOUT);
    applied(
        backend
            .resolve(lost(&redelivered.attempt(), redelivery_until(queue_until)))
            .await?,
    )?;
    let status = assert_status_is_the_projection(
        backend,
        &redelivered_id,
        "a call whose attempt was lost and redelivered",
    )
    .await?;
    assert_eq!(
        (status.state, status.attempts),
        (CallState::Queued, 2),
        "the redelivery is the second attempt"
    );
    Ok(())
}

async fn a_completed_call_keeps_its_outcome<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        new_call(&op("acme.orders.v1.Orders/Create"), backend.now().await?),
    )
    .await?;
    accepted(
        backend
            .complete(&running.attempt(), ok_result("done"), Next::Final)
            .await?,
    )?;
    let status =
        assert_status_is_the_projection(backend, &running.call_id(), "a completed call").await?;
    assert_eq!(
        (
            status.state,
            status
                .outcome
                .map(|outcome| (outcome.code(), outcome.attempts)),
            status.cancel_requested,
            status.unicast,
        ),
        (
            CallState::Completed,
            Some((OutcomeCode::Ok, 1)),
            false,
            Some(UnicastStatus {
                pending_outcome: None
            }),
        ),
        "it is completed with its outcome"
    );
    Ok(())
}

async fn a_cancel_that_stops_an_attempt_is_pending_and_requested<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        new_call(&op("acme.orders.v1.Orders/Create"), backend.now().await?),
    )
    .await?;
    let id = running.call_id();
    backend.cancel(by_id(id), cancel_request()).await?;
    let status =
        assert_status_is_the_projection(backend, &id, "a call whose running attempt is stopping")
            .await?;
    assert_eq!(
        (
            status.state,
            status.cancel_requested,
            status
                .unicast
                .and_then(|unicast| unicast.pending_outcome)
                .map(|pending| pending.code()),
            status.outcome,
        ),
        (CallState::Running, true, Some(OutcomeCode::Cancelled), None),
        "the call runs on, the cancel stands, and the outcome Ostrel decided is pending while the attempt stops"
    );
    Ok(())
}

pub async fn f457_the_status_of_a_broadcast_has_no_unicast_branch_once_dispatched_and_carries_what_it_decided<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (waiting, _whose) = admitted(&fixture, ExchangePattern::StreamRequest, true).await?;
    let status = assert_status_is_the_projection(
        backend,
        &waiting.call_id,
        "a Broadcast not yet dispatched",
    )
    .await?;
    assert_eq!(
        (
            status.policy.map(|policy| policy.dispatch),
            status.unicast,
            status.attempts,
        ),
        (
            Some(Dispatch::Broadcast.into()),
            Some(UnicastStatus {
                pending_outcome: None
            }),
            0
        ),
        "before its dispatch a Broadcast is the one branch every call is"
    );

    let mut time = Passing::new();
    let (call, _whose) = broadcast_running(&fixture, CollectRule::FirstOk, &mut time).await?;
    let status =
        assert_status_is_the_projection(backend, &call.call_id, "a Broadcast whose branches run")
            .await?;
    assert_eq!(
        (status.unicast, status.attempts, status.decided_outcome),
        (None, 2, None),
        "dispatched, it has a branch per group, one attempt each, and has decided nothing"
    );

    time.on(&fixture).await?;
    let eu = branch_attempt(call.call_id, "eu");
    accepted(backend.complete(&eu, ok_result("eu"), Next::Final).await?)?;
    let status = assert_status_is_the_projection(
        backend,
        &call.call_id,
        "a Broadcast whose collect is decided",
    )
    .await?;
    let decided = status.decided_outcome.ok_or(ConformanceError::Setup {
        what: "the first answer decides a FIRST_OK collect",
    })?;
    assert_eq!(
        (
            decided.outcome.code(),
            decided
                .branches
                .iter()
                .map(|branch| branch.group.as_str())
                .collect::<Vec<_>>(),
        ),
        (OutcomeCode::Ok, vec!["eu", "us"]),
        "the decision with each branch as it stood, in the order of the dispatch"
    );
    a_broadcast_branch_that_retried_has_its_attempts_counted_once_dispatched(factory).await
}

async fn a_broadcast_branch_that_retried_has_its_attempts_counted_once_dispatched<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut time = Passing::new();
    let (call, _whose) = broadcast_running(&fixture, CollectRule::All, &mut time).await?;
    let retry_at = later(backend.now().await?, ATTEMPT_LEASE_TTL);
    accepted(
        backend
            .complete(
                &branch_attempt(call.call_id, "eu"),
                app_error(true),
                Next::RetryAt(retry_at),
            )
            .await?,
    )?;
    let status = assert_status_is_the_projection(
        backend,
        &call.call_id,
        "a Broadcast whose branch backs off for a retry",
    )
    .await?;
    assert_eq!(
        status.attempts, 2,
        "the retry that is scheduled and not dispatched is not an attempt: eu has one, us has one"
    );

    fixture.clock().set(retry_at)?;
    backend
        .dispatch(&call.call_id, retry_branch("eu", 2, call.deadline()))
        .await?;
    let retrying = responder_in(backend, "eu-again", "eu").await?;
    backend
        .claim_invocations(claim_request(&retrying, "claim-eu-again", 1))
        .await?;
    let status = assert_status_is_the_projection(
        backend,
        &call.call_id,
        "a Broadcast whose branch runs its retry",
    )
    .await?;
    assert_eq!(
        status.attempts, 3,
        "the retried branch has two attempts and the other one"
    );
    Ok(())
}

pub async fn f458_a_call_that_has_expired_has_no_status_as_it_has_no_record<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        new_call(&op("acme.orders.v1.Orders/Create"), backend.now().await?),
    )
    .await?;
    let id = running.call_id();
    accepted(
        backend
            .complete(&running.attempt(), ok_result("done"), Next::Final)
            .await?,
    )?;
    let expires_at = record_of(backend, &id)
        .await?
        .expires_at
        .ok_or(ConformanceError::Setup {
            what: "a completed call has an expiry",
        })?;
    assert!(
        backend.call_status(&id).await?.is_some(),
        "before its expiry the call has a status"
    );

    let just_before = Ts::try_from(expires_at.unix_micros() - 1).map_err(|_unrepresentable| {
        ConformanceError::Setup {
            what: "the instant before an expiry is representable",
        }
    })?;
    fixture.clock().set(just_before)?;
    assert!(
        backend.call(&id).await?.is_some(),
        "a microsecond before its expiry the call has its record"
    );
    assert!(backend.call_status(&id).await?.is_some(), "and its status");

    fixture.clock().set(expires_at)?;
    assert_eq!(
        backend.call(&id).await?,
        None,
        "at its expiry the call has no record"
    );
    assert_eq!(backend.call_status(&id).await?, None, "and so no status");
    Ok(())
}

pub async fn f459_a_call_admitted_without_the_facts_of_a_status_has_the_status_of_its_record<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for forgotten in [
        &[StatusFact::TimeoutMs, StatusFact::Encrypt][..],
        &[StatusFact::TimeoutMs][..],
        &[StatusFact::Encrypt][..],
    ] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let mut call = new_call(&op("acme.orders.v1.Orders/Create"), backend.now().await?);
        call.record
            .policy
            .as_mut()
            .ok_or(ConformanceError::Setup {
                what: "the sample call has a policy",
            })?
            .encrypt_payloads = true;
        let running = run(&fixture, call).await?;
        let id = running.call_id();
        let before = status_of(backend, &id).await?;

        factory
            .forget_status_facts(backend.inner(), &id, forgotten)
            .await
            .map_err(|source| ConformanceError::Factory { source })?;

        let record = record_of(backend, &id).await?;
        let status = status_of(backend, &id).await?;
        assert_eq!(
            status,
            CallStatus::of_record(&record),
            "the status is the projection of the record, without {forgotten:?}"
        );
        assert_eq!(
            status, before,
            "and it is what it was while the facts were kept, without {forgotten:?}"
        );
        assert_eq!(
            status.policy.map(|policy| policy.encrypt_payloads),
            Some(true),
            "the encryption of the policy is read from the record, not assumed, without {forgotten:?}"
        );
    }
    Ok(())
}
