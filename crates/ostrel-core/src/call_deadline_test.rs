use std::time::Duration;

use ostrel_backend::BackendError;
use ostrel_backend::types::{
    CallState, Channel, Event, ExpiryKind, Next, Resolve, ResolveReason, ResolveTarget,
};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use super::*;
use crate::test_backend::{FakeCall, TransitionReply};
use crate::test_support::{CallFixture, CallSettings};

/// The stop reason a call's own deadline gives the attempt it stops.
const DEADLINE: &str = "DEADLINE";

/// How far past a 30 s deadline the tests move Backend time.
const PAST_THE_DEADLINE: Duration = Duration::from_secs(31);

fn deadline_of(call_id: CallId) -> Resolve {
    Resolve {
        reason: ResolveReason::Deadline,
        target: ResolveTarget::Call(call_id),
        next: Next::Final,
    }
}

fn deadline_exceeded(call_id: CallId, executed: Executed, attempts: u32) -> Outcome {
    Outcome {
        code: OutcomeCode::DeadlineExceeded.into(),
        executed: executed.into(),
        attempts,
        call_id: call_id.to_string(),
        ..Outcome::default()
    }
}

#[tokio::test]
async fn the_deadline_of_an_admitted_call_completes_it_without_executing() {
    let fixture = CallFixture::admitted(CallSettings::default()).await;
    fixture
        .clock
        .advance(PAST_THE_DEADLINE)
        .expect("the test clock stays in range");

    let reached = reach_deadline(&fixture.backend, fixture.call_id)
        .await
        .expect("the deadline ends the call");

    assert_eq!(reached, DeadlineReached::Applied);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![FakeCall::Resolve(deadline_of(fixture.call_id))]
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Completed)
    );
    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id),
        Some(deadline_exceeded(fixture.call_id, Executed::No, 0)),
        "no attempt of the call was ever dispatched, so nothing ran"
    );
}

#[tokio::test]
async fn the_deadline_of_a_queued_call_takes_its_invocation_out_of_the_queue() {
    let fixture = CallFixture::queued(CallSettings::default()).await;
    fixture
        .clock
        .advance(PAST_THE_DEADLINE)
        .expect("the test clock stays in range");

    let reached = reach_deadline(&fixture.backend, fixture.call_id)
        .await
        .expect("the deadline ends the call");

    assert_eq!(reached, DeadlineReached::Applied);
    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id),
        Some(deadline_exceeded(fixture.call_id, Executed::No, 1)),
        "the attempt was dispatched but never claimed, so nothing ran"
    );
    assert_eq!(
        fixture.attempt_entry(ExpiryKind::Queue),
        None,
        "the queued invocation is gone"
    );
    assert_eq!(
        fixture.call_entry(ExpiryKind::CallDeadline),
        None,
        "a terminal call keeps no deadline entry"
    );
}

#[tokio::test]
async fn the_deadline_of_a_running_call_stops_its_attempt_with_the_outcome_pending() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    fixture
        .clock
        .advance(PAST_THE_DEADLINE)
        .expect("the test clock stays in range");

    let reached = reach_deadline(&fixture.backend, fixture.call_id)
        .await
        .expect("the deadline stops the attempt");

    assert_eq!(reached, DeadlineReached::Applied);
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Running),
        "the call completes only once its attempt has ended"
    );
    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id),
        None,
        "the outcome is pending, not final"
    );
    assert_eq!(
        fixture.backend.pending_outcome_of(&fixture.call_id),
        Some(deadline_exceeded(fixture.call_id, Executed::Unknown, 1)),
        "the attempt may be running the handler, so whether it executed is unknown"
    );
    let attempt = fixture
        .backend
        .attempt_of(&fixture.call_id)
        .expect("the call has a claimed attempt");
    assert_eq!(
        attempt.stopping.map(|stopping| stopping.reason),
        Some(DEADLINE.to_owned())
    );
    assert_eq!(attempt.ended_at, None, "the attempt runs on until it stops");
}

#[tokio::test]
async fn the_deadline_of_a_running_call_sends_its_responder_a_cancel() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    fixture
        .clock
        .advance(PAST_THE_DEADLINE)
        .expect("the test clock stays in range");

    reach_deadline(&fixture.backend, fixture.call_id)
        .await
        .expect("the deadline stops the attempt");

    assert_eq!(
        fixture.backend.published(),
        vec![
            (
                Channel::Node(fixture.node_id),
                Event::CancelAttempt {
                    attempt: fixture.attempt.clone(),
                    reason: DEADLINE.to_owned(),
                }
            ),
            (
                Channel::Call(fixture.call_id),
                Event::CallChanged {
                    call_id: fixture.call_id,
                    state: CallState::Running,
                }
            ),
        ],
        "the fast path reaches the node holding the attempt's Session"
    );
}

#[tokio::test]
async fn a_deadline_backend_time_has_not_reached_changes_nothing() {
    let fixture = CallFixture::running(CallSettings::default()).await;

    let reached = reach_deadline(&fixture.backend, fixture.call_id)
        .await
        .expect("the deadline is not due");

    assert_eq!(
        reached,
        DeadlineReached::Stale,
        "the Backend's own clock decides when a deadline has come"
    );
    assert_eq!(
        fixture
            .backend
            .attempt_of(&fixture.call_id)
            .expect("the call has a claimed attempt")
            .stopping,
        None
    );
}

#[tokio::test]
async fn the_deadline_of_a_call_that_already_finished_changes_nothing() {
    let fixture = CallFixture::queued(CallSettings::default()).await;
    reach_deadline(&fixture.backend, fixture.call_id)
        .await
        .expect("the deadline is not due");
    fixture
        .clock
        .advance(PAST_THE_DEADLINE)
        .expect("the test clock stays in range");
    reach_deadline(&fixture.backend, fixture.call_id)
        .await
        .expect("the deadline ends the call");
    let completed = fixture.backend.outcome_of(&fixture.call_id);

    let again = reach_deadline(&fixture.backend, fixture.call_id)
        .await
        .expect("the deadline has nothing left to do");

    assert_eq!(again, DeadlineReached::Stale);
    assert_eq!(fixture.backend.outcome_of(&fixture.call_id), completed);
}

#[tokio::test]
async fn the_deadline_of_a_running_call_reached_twice_stops_its_attempt_once() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    fixture
        .clock
        .advance(PAST_THE_DEADLINE)
        .expect("the test clock stays in range");
    reach_deadline(&fixture.backend, fixture.call_id)
        .await
        .expect("the deadline stops the attempt");
    let stopping = fixture
        .backend
        .attempt_of(&fixture.call_id)
        .expect("the call has a claimed attempt")
        .stopping;
    fixture.backend.take_calls();

    let again = reach_deadline(&fixture.backend, fixture.call_id)
        .await
        .expect("the deadline has nothing left to do");

    assert_eq!(again, DeadlineReached::Stale);
    assert_eq!(
        fixture
            .backend
            .attempt_of(&fixture.call_id)
            .expect("the call has a claimed attempt")
            .stopping,
        stopping,
        "the attempt keeps the instant it started stopping at"
    );
}

#[tokio::test]
async fn the_deadline_of_an_unknown_call_acknowledges_its_entry() {
    let fixture = CallFixture::queued(CallSettings::default()).await;
    let (entry, _) = fixture
        .call_entry(ExpiryKind::CallDeadline)
        .expect("an admitted call has a deadline entry");
    let gone = CallId::generate();

    let reached = deadline_due(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        gone,
    )
    .await
    .expect("the deadline has nothing to do");

    assert_eq!(reached, DeadlineReached::Stale);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Resolve(deadline_of(gone)),
            FakeCall::AckExpired {
                kind: ExpiryKind::CallDeadline,
                ids: vec![entry],
            },
        ]
    );
}

#[tokio::test]
async fn the_deadline_entry_of_a_call_that_took_the_transition_is_left_to_it() {
    let fixture = CallFixture::queued(CallSettings::default()).await;
    let (entry, _) = fixture
        .call_entry(ExpiryKind::CallDeadline)
        .expect("an admitted call has a deadline entry");
    fixture
        .clock
        .advance(PAST_THE_DEADLINE)
        .expect("the test clock stays in range");

    let reached = deadline_due(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        fixture.call_id,
    )
    .await
    .expect("the deadline ends the call");

    assert_eq!(reached, DeadlineReached::Applied);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![FakeCall::Resolve(deadline_of(fixture.call_id))],
        "the transition out of a non-terminal state removes the entry itself"
    );
}

#[tokio::test]
async fn a_deadline_the_backend_did_not_take_is_reported() {
    let fixture = CallFixture::queued(CallSettings::default()).await;
    fixture
        .backend
        .script_resolves([TransitionReply::NotExecuted]);

    let failed = reach_deadline(&fixture.backend, fixture.call_id).await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Queued),
        "the call keeps its deadline entry for the next reaper"
    );
    assert!(fixture.call_entry(ExpiryKind::CallDeadline).is_some());
}
