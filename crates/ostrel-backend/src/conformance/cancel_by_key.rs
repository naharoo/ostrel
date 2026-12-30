//! Cancel by idempotency key: the call the Dedup Record of an op, scope and key names is cancelled exactly as by
//! its id, atomically with the lookup, and a cancel sent again reports a replay.

use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use ostrel_values::{NodeId, Ts};

use super::dedup::{KEY, SCOPE, TERMS, concurrently, idempotent, in_flight, keyed_with, record};
use super::event_stream::{assert_injector_discards, assert_silent, heartbeat};
use super::events::next_event;
use super::retrying::{
    attempt_moved, call_of_moved, cancel_request, made_again_admitted_at, made_new,
};
use super::samples::{
    branches_to, claim_request, dispatch_to, earlier, group, later, op, registration, session,
};
use super::scenarios::{call_outcome, ok_result, queue, record_of, run};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::types::{
    AttemptPhase, AttemptState, CallMove, CallSelector, CallState, CancelMark, CancelRequest,
    CancelResult, Channel, CollectRule, DispatchSpec, Event, Made, Next, Target, Transition,
};
use crate::{Backend, BackendError};

const ONE_MICROSECOND: Duration = Duration::from_micros(1);

fn create() -> OpId {
    op("acme.orders.v1.Orders/Create")
}

fn by_key(scope: &str, key: &str) -> CallSelector {
    CallSelector::IdempotencyKey {
        op: create(),
        scope: scope.to_owned(),
        key: key.to_owned(),
    }
}

/// A move of a call of [`create`] that the shard of its key admitted at `admitted_at`.
fn call_moved(
    admitted_at: Ts,
    left: CallState,
    entered: CallState,
    outcome: Option<Outcome>,
) -> CallMove {
    call_of_moved(create(), admitted_at, left, entered, outcome)
}

fn sample_key() -> CallSelector {
    by_key(SCOPE, KEY)
}

fn cancelled(call_id: CallId, executed: Executed, attempts: u32) -> Outcome {
    call_outcome(call_id, OutcomeCode::Cancelled, executed, attempts)
}

pub async fn f48_cancel_by_key_cancels_the_call_its_record_names_within_its_scope<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_running_call_stops_as_by_its_id(factory).await?;
    an_unclaimed_call_finishes_and_releases_its_record(factory).await?;
    another_scope_op_or_key_finds_nothing_and_changes_nothing(factory).await?;
    a_completed_record_names_a_finished_call_until_it_expires(factory).await?;
    a_broadcast_is_cancelled_as_by_its_id(factory).await?;
    a_long_reason_is_invalid(factory).await?;
    parallel_cancels_make_one_cancel(factory).await
}

async fn a_running_call_stops_as_by_its_id<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = idempotent(conformance_start(), "request-a");
    let running = run(&fixture, call.clone()).await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(running.responder.node_id)])
        .await?;
    let cancelled_at = call.shard_time_at(fixture.clock().advance(Duration::from_secs(1))?);

    assert_eq!(
        backend.cancel(sample_key(), cancel_request()).await?,
        CancelResult::Stopping {
            call_id: running.call_id(),
            moved: made_new(
                call_moved(
                    call.admitted_at(),
                    CallState::Running,
                    CallState::Running,
                    None
                ),
                vec![attempt_moved(
                    &running.attempt(),
                    AttemptPhase::Running,
                    AttemptPhase::Stopping,
                    None
                )]
            ),
        },
        "a cancel by key starts the attempt of the call the record names stopping"
    );
    assert_eq!(
        next_event(&mut node_events).await?,
        Event::CancelAttempt {
            attempt: running.attempt(),
            reason: cancel_request().reason,
        },
        "the node holding the attempt is told to cancel it"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?.cancel,
        Some(CancelMark {
            requested_at: cancelled_at,
            reason: cancel_request().reason,
            by: cancel_request().by,
        }),
        "the call records the cancel"
    );
    assert_eq!(
        record(backend, &create()).await?.map(|held| held.state),
        Some(in_flight()),
        "the record stays in flight while the attempt stops"
    );
    assert_eq!(
        backend.cancel(sample_key(), cancel_request()).await?,
        CancelResult::Stopping {
            call_id: running.call_id(),
            moved: made_again_admitted_at(
                call.admitted_at(),
                CallState::Running,
                None,
                vec![attempt_moved(
                    &running.attempt(),
                    AttemptPhase::Stopping,
                    AttemptPhase::Stopping,
                    None
                )]
            ),
        },
        "a cancel by key sent again finds the attempt stopping and reports a replay"
    );
    assert_silent(
        backend,
        Channel::Node(running.responder.node_id),
        &mut node_events,
        "the replay told the node nothing",
    )
    .await?;
    assert_eq!(
        backend
            .progress(&[heartbeat(
                &running.attempt(),
                "responder-session",
                running.responder.node_id
            )])
            .await?,
        vec![AttemptState::CancelRequested {
            reason: cancel_request().reason,
        }],
        "the heartbeat asks for the cancel"
    );
    Ok(())
}

async fn an_unclaimed_call_finishes_and_releases_its_record<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = idempotent(conformance_start(), "request-a");
    queue(backend, &call).await?;
    let outcome = cancelled(call.call_id, Executed::No, 1);

    assert_eq!(
        backend.cancel(sample_key(), cancel_request()).await?,
        CancelResult::Finished {
            call_id: call.call_id,
            outcome: outcome.clone(),
            moved: made_new(
                call_moved(
                    call.admitted_at(),
                    CallState::Queued,
                    CallState::Completed,
                    Some(outcome.clone())
                ),
                Vec::new()
            ),
        },
        "a cancel by key completes an unclaimed call CANCELLED, executed NO"
    );
    assert_eq!(
        record_of(backend, &call.call_id).await?.outcome,
        Some(outcome),
        "the call is completed"
    );
    assert_eq!(
        record(backend, &create()).await?,
        None,
        "a call nothing executed releases its record"
    );
    assert_eq!(
        backend.cancel(sample_key(), cancel_request()).await?,
        CancelResult::NotFound,
        "the key names no call any more, so the cancel sent again finds nothing"
    );
    Ok(())
}

async fn another_scope_op_or_key_finds_nothing_and_changes_nothing<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, idempotent(conformance_start(), "request-a")).await?;
    let before = record_of(backend, &running.call_id()).await?;
    let held = record(backend, &create()).await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(running.responder.node_id)])
        .await?;
    let mut call_events = backend
        .subscribe(&[Channel::Call(running.call_id())])
        .await?;

    let misses = [
        (
            "a key of another scope",
            by_key("user:https://issuer.example|bob", KEY),
        ),
        ("an unknown key", by_key(SCOPE, "order-18")),
        (
            "a key of another op",
            CallSelector::IdempotencyKey {
                op: op("acme.orders.v1.Orders/Ship"),
                scope: SCOPE.to_owned(),
                key: KEY.to_owned(),
            },
        ),
        ("an empty key", by_key(SCOPE, "")),
        ("an empty scope", by_key("", KEY)),
    ];
    for (what, selector) in misses {
        assert_eq!(
            backend.cancel(selector, cancel_request()).await?,
            CancelResult::NotFound,
            "{what} names no call"
        );
    }
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        before,
        "the call is as it was"
    );
    assert_eq!(
        record(backend, &create()).await?,
        held,
        "and so is its record"
    );
    assert_silent(
        backend,
        Channel::Node(running.responder.node_id),
        &mut node_events,
        "no node was told to cancel",
    )
    .await?;
    assert_silent(
        backend,
        Channel::Call(running.call_id()),
        &mut call_events,
        "nothing was published on the call",
    )
    .await?;
    Ok(())
}

async fn a_completed_record_names_a_finished_call_until_it_expires<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = idempotent(conformance_start(), "request-a");
    let running = run(&fixture, call.clone()).await?;
    fixture.clock().advance(Duration::from_secs(2))?;
    backend
        .complete(&running.attempt(), ok_result("ok"), Next::Final)
        .await?;
    let ok = call_outcome(running.call_id(), OutcomeCode::Ok, Executed::Yes, 1);
    let completed = record_of(backend, &running.call_id()).await?;
    let expires_at = later(call.admitted_at(), TERMS.window);

    fixture
        .clock()
        .set(call.test_time_at(earlier(expires_at, ONE_MICROSECOND)))?;
    assert_eq!(
        backend.cancel(sample_key(), cancel_request()).await?,
        CancelResult::Finished {
            call_id: running.call_id(),
            outcome: ok.clone(),
            moved: made_again_admitted_at(
                call.admitted_at(),
                CallState::Completed,
                Some(ok),
                Vec::new()
            ),
        },
        "a cancel by key of a completed record reports the finished call, a replay"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        completed,
        "and changes nothing"
    );

    fixture.clock().set(call.test_time_at(expires_at))?;
    assert_eq!(
        backend.cancel(sample_key(), cancel_request()).await?,
        CancelResult::NotFound,
        "an expired record names no call, though the call keeps its result"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        completed,
        "and changes nothing"
    );
    Ok(())
}

async fn a_broadcast_is_cancelled_as_by_its_id<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let alerts = op("acme.alerts.v1.Alerts/Raise");
    let mut call = keyed_with(
        &alerts,
        conformance_start(),
        (SCOPE, KEY),
        "request-a",
        TERMS,
    );
    if let Some(policy) = call.record.policy.as_mut() {
        policy.dispatch = Dispatch::Broadcast.into();
    }
    let eu = registration(
        &session("eu-session"),
        NodeId::generate(),
        &group("eu"),
        std::slice::from_ref(&alerts),
    );
    let us = registration(
        &session("us-session"),
        NodeId::generate(),
        &group("us"),
        std::slice::from_ref(&alerts),
    );
    backend.register(eu.clone()).await?;
    backend.register(us.clone()).await?;
    backend.admit(call.clone()).await?;
    let dispatched = backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                target: Target::Broadcast {
                    branches: branches_to(vec![group("eu"), group("us")]),
                },
                collect: Some(CollectRule::All),
                ..dispatch_to(&group("unused"), call.deadline())
            },
        )
        .await?;
    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "the Broadcast is dispatched: {dispatched:?}"
    );
    let claimed = backend
        .claim_invocations(claim_request(&eu, "eu-claim", 1))
        .await?;
    assert_eq!(
        claimed.invocations.len(),
        1,
        "the eu responder claims its branch"
    );

    let stopped = backend
        .cancel(
            CallSelector::IdempotencyKey {
                op: alerts.clone(),
                scope: SCOPE.to_owned(),
                key: KEY.to_owned(),
            },
            cancel_request(),
        )
        .await?;
    assert!(
        matches!(&stopped, CancelResult::Stopping { call_id, moved } if *call_id == call.call_id && moved.made == Made::New),
        "a cancel by key stops the running branch of the Broadcast: {stopped:?}"
    );
    let decided = record_of(backend, &call.call_id).await?.decided_outcome;
    assert_eq!(
        decided.map(|decided| decided.outcome.code()),
        Some(OutcomeCode::Cancelled),
        "and decides it CANCELLED at once"
    );
    let again = backend
        .cancel(
            CallSelector::IdempotencyKey {
                op: alerts,
                scope: SCOPE.to_owned(),
                key: KEY.to_owned(),
            },
            cancel_request(),
        )
        .await?;
    assert!(
        matches!(&again, CancelResult::Finished { call_id, outcome, moved }
            if *call_id == call.call_id && outcome.code() == OutcomeCode::Cancelled && moved.made == Made::Replay),
        "a cancel by key sent again finds the Broadcast decided and reports a replay: {again:?}"
    );
    Ok(())
}

async fn a_long_reason_is_invalid<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, idempotent(conformance_start(), "request-a")).await?;
    let before = record_of(backend, &running.call_id()).await?;

    let rejected = backend
        .cancel(
            sample_key(),
            CancelRequest {
                reason: "é".repeat(257),
                by: "client-a".to_owned(),
            },
        )
        .await;
    assert!(
        matches!(rejected, Err(BackendError::Invalid { .. })),
        "a reason longer than 256 characters is invalid: {rejected:?}"
    );
    let unknown = backend
        .cancel(
            by_key(SCOPE, "order-18"),
            CancelRequest {
                reason: "é".repeat(257),
                by: "client-a".to_owned(),
            },
        )
        .await;
    assert!(
        matches!(unknown, Err(BackendError::Invalid { .. })),
        "and so it is for a key that names no call: {unknown:?}"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        before,
        "the rejected cancels changed nothing"
    );
    Ok(())
}

async fn parallel_cancels_make_one_cancel<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    const CANCELS: usize = 10;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, idempotent(conformance_start(), "request-a")).await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(running.responder.node_id)])
        .await?;

    let answers = concurrently(
        (0..CANCELS)
            .map(|_| backend.cancel(sample_key(), cancel_request()))
            .collect(),
    )
    .await;
    let mut made = Vec::new();
    for answer in answers {
        let CancelResult::Stopping { call_id, moved } = answer? else {
            return Err(ConformanceError::Setup {
                what: "a racing cancel by key stops the running call",
            });
        };
        assert_eq!(call_id, running.call_id());
        made.push(moved.made);
    }
    assert_eq!(
        made.iter().filter(|made| **made == Made::New).count(),
        1,
        "of {CANCELS} racing cancels by key exactly one makes the cancel"
    );
    assert_eq!(
        made.iter().filter(|made| **made == Made::Replay).count(),
        CANCELS - 1,
        "and the others report a replay"
    );
    assert_eq!(
        next_event(&mut node_events).await?,
        Event::CancelAttempt {
            attempt: running.attempt(),
            reason: cancel_request().reason,
        },
        "the node is told once"
    );
    assert_silent(
        backend,
        Channel::Node(running.responder.node_id),
        &mut node_events,
        "and only once",
    )
    .await?;
    Ok(())
}

pub async fn f182_a_cancel_by_key_executed_twice_or_whose_answer_was_lost_takes_effect_once<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_running_call_cancelled_twice_publishes_once(factory).await?;
    an_unclaimed_call_cancelled_twice_is_cancelled_once(factory).await?;
    a_cancel_not_executed_changes_nothing_and_is_sent_again(factory).await?;
    a_lost_cancel_event_is_made_up_by_the_heartbeat(factory).await
}

async fn a_running_call_cancelled_twice_publishes_once<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = idempotent(conformance_start(), "request-a");
    let running = run(&fixture, call.clone()).await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(running.responder.node_id)])
        .await?;
    let mut call_events = backend
        .subscribe(&[Channel::Call(running.call_id())])
        .await?;

    fixture.faults().duplicate(1);
    assert_eq!(
        backend.cancel(sample_key(), cancel_request()).await?,
        CancelResult::Stopping {
            call_id: running.call_id(),
            moved: made_again_admitted_at(
                call.admitted_at(),
                CallState::Running,
                None,
                vec![attempt_moved(
                    &running.attempt(),
                    AttemptPhase::Stopping,
                    AttemptPhase::Stopping,
                    None
                )]
            ),
        },
        "the cancel executed twice answers with the second execution: a replay"
    );
    assert_eq!(
        next_event(&mut node_events).await?,
        Event::CancelAttempt {
            attempt: running.attempt(),
            reason: cancel_request().reason,
        },
        "the node was told by the first execution"
    );
    assert_silent(
        backend,
        Channel::Node(running.responder.node_id),
        &mut node_events,
        "and not by the second",
    )
    .await?;
    assert_eq!(
        next_event(&mut call_events).await?,
        Event::CallChanged {
            call_id: running.call_id(),
            state: CallState::Running,
        },
        "the call's watchers learned of the cancel"
    );
    assert_silent(
        backend,
        Channel::Call(running.call_id()),
        &mut call_events,
        "once",
    )
    .await?;
    Ok(())
}

async fn an_unclaimed_call_cancelled_twice_is_cancelled_once<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = idempotent(conformance_start(), "request-a");
    queue(backend, &call).await?;
    let mut call_events = backend.subscribe(&[Channel::Call(call.call_id)]).await?;

    fixture.faults().duplicate(1);
    assert_eq!(
        backend.cancel(sample_key(), cancel_request()).await?,
        CancelResult::NotFound,
        "the first execution released the record, so the second finds no call"
    );
    assert_eq!(
        record_of(backend, &call.call_id).await?.outcome,
        Some(cancelled(call.call_id, Executed::No, 1)),
        "the call is CANCELLED, once"
    );
    assert_eq!(
        next_event(&mut call_events).await?,
        Event::CallChanged {
            call_id: call.call_id,
            state: CallState::Completed,
        },
        "the end of the call was published"
    );
    assert_silent(
        backend,
        Channel::Call(call.call_id),
        &mut call_events,
        "once",
    )
    .await?;
    assert_eq!(
        backend
            .cancel(CallSelector::CallId(call.call_id), cancel_request())
            .await?,
        CancelResult::Finished {
            call_id: call.call_id,
            outcome: cancelled(call.call_id, Executed::No, 1),
            moved: made_again_admitted_at(
                call.admitted_at(),
                CallState::Completed,
                Some(cancelled(call.call_id, Executed::No, 1)),
                Vec::new()
            ),
        },
        "the call id the caller holds still answers with the outcome"
    );
    Ok(())
}

async fn a_cancel_not_executed_changes_nothing_and_is_sent_again<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, idempotent(conformance_start(), "request-a")).await?;
    let before = record_of(backend, &running.call_id()).await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(running.responder.node_id)])
        .await?;

    fixture.faults().make_unavailable(1);
    let refused = backend.cancel(sample_key(), cancel_request()).await;
    assert!(
        matches!(&refused, Err(error) if error.proves_not_executed()),
        "the cancel was not executed: {refused:?}"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        before,
        "nothing changed"
    );
    assert_silent(
        backend,
        Channel::Node(running.responder.node_id),
        &mut node_events,
        "and nothing was published",
    )
    .await?;
    assert!(
        matches!(
            backend.cancel(sample_key(), cancel_request()).await?,
            CancelResult::Stopping { moved, .. } if moved.made == Made::New
        ),
        "the cancel sent again makes the cancel"
    );
    Ok(())
}

async fn a_lost_cancel_event_is_made_up_by_the_heartbeat<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, idempotent(conformance_start(), "request-a")).await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(running.responder.node_id)])
        .await?;
    fixture.faults().drop_notifications();

    fixture.faults().duplicate(1);
    assert!(
        matches!(
            backend.cancel(sample_key(), cancel_request()).await?,
            CancelResult::Stopping { moved, .. } if moved.made == Made::Replay
        ),
        "the answer of the second execution is a replay"
    );
    assert_injector_discards(&mut node_events, "the injector discards the cancel event").await;
    let renewed = fixture.clock().advance(Duration::from_secs(1))?;
    assert_eq!(
        backend
            .progress(&[heartbeat(
                &running.attempt(),
                "responder-session",
                running.responder.node_id
            )])
            .await?,
        vec![AttemptState::CancelRequested {
            reason: cancel_request().reason,
        }],
        "the heartbeat of the responder, at {renewed}, still asks for the cancel"
    );
    Ok(())
}
