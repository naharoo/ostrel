use bytes::Bytes;
use ostrel_backend::BackendError;
use ostrel_backend::types::{
    CallState, Channel, ClaimId, Event, ExpiryId, ExpiryKind, ExpirySubject, Next, Resolve,
    ResolveReason, ResolveTarget, StreamDirection, StreamItem, StreamRef,
};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use super::*;
use crate::test_backend::{FailingMethod, FakeCall, TransitionReply};
use crate::test_support::{CallFixture, CallSettings, IDLE_TIMEOUT};

fn up(call_id: CallId) -> StreamRef {
    StreamRef {
        call_id,
        direction: StreamDirection::Up,
    }
}

fn end_of(reason: ResolveReason, call_id: CallId) -> Resolve {
    Resolve {
        reason,
        target: ResolveTarget::Call(call_id),
        next: Next::Final,
    }
}

fn ended_with(
    call_id: CallId,
    code: OutcomeCode,
    detail_code: &str,
    executed: Executed,
    attempts: u32,
) -> Outcome {
    Outcome {
        code: code.into(),
        executed: executed.into(),
        detail_code: detail_code.to_owned(),
        attempts,
        call_id: call_id.to_string(),
        ..Outcome::default()
    }
}

/// Takes one item on the stream of the call, which arms its idle entry `IDLE_TIMEOUT` ahead.
async fn take_an_item(fixture: &CallFixture) {
    let channel = up(fixture.call_id);
    fixture
        .backend
        .grant(&channel, 4, 64)
        .await
        .expect("the fake takes the grant");
    fixture
        .backend
        .append(
            &channel,
            StreamItem::Item {
                seq: 1,
                payload: Bytes::from_static(b"a"),
                charged: 1,
            },
        )
        .await
        .expect("the fake takes the item");
}

fn idle_subject(fixture: &CallFixture) -> ExpirySubject {
    ExpirySubject::Call(fixture.call_id)
}

/// The idle entry of the call, claimed by a reaper once `IDLE_TIMEOUT` has passed since its item.
fn claim_the_idle_entry(fixture: &CallFixture) -> (ExpiryId, ClaimId) {
    fixture
        .clock
        .advance(IDLE_TIMEOUT)
        .expect("the test clock stays in range");
    let (entry, _due) = fixture
        .backend
        .expiry_entry(ExpiryKind::StreamIdle, &idle_subject(fixture))
        .expect("the item armed an idle entry");
    let claim = fixture
        .backend
        .claimed_by_a_reaper(ExpiryKind::StreamIdle, &idle_subject(fixture));
    (entry, claim)
}

#[tokio::test]
async fn a_stream_nobody_claimed_is_not_idle_however_long_it_waits() {
    let fixture = CallFixture::admitted_stream(CallSettings::default()).await;
    take_an_item(&fixture).await;
    fixture
        .clock
        .advance(IDLE_TIMEOUT * 2)
        .expect("the test clock stays in range");
    assert_eq!(
        fixture
            .backend
            .expiry_entry(ExpiryKind::StreamIdle, &idle_subject(&fixture)),
        None,
        "an item taken before the claim armed no idle entry"
    );
    let entry = ExpiryId::try_from("an-entry").expect("the test entry id is not empty");
    fixture.backend.take_calls();

    let ended = stream_idle_due(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        fixture.call_id,
    )
    .await
    .expect("the idle end is handled");

    assert_eq!(ended, StreamEnded::Stale);
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Admitted),
        "the call still waits for its Responder"
    );
}

#[tokio::test]
async fn an_idle_stream_a_responder_runs_stops_its_attempt_with_the_outcome_pending() {
    let fixture = CallFixture::running_stream(CallSettings::default()).await;
    take_an_item(&fixture).await;
    let (entry, claim) = claim_the_idle_entry(&fixture);
    let mut node_events = fixture
        .backend
        .subscribe(&[Channel::Node(fixture.node_id)])
        .await
        .expect("the fake subscribes");

    let ended = stream_idle_due(&fixture.backend, &entry, &claim, fixture.call_id)
        .await
        .expect("the idle end is handled");

    assert_eq!(ended, StreamEnded::Applied);
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Running),
        "the call completes when its attempt ends"
    );
    assert_eq!(
        fixture.backend.pending_outcome_of(&fixture.call_id),
        Some(ended_with(
            fixture.call_id,
            OutcomeCode::DeadlineExceeded,
            "IDLE_TIMEOUT",
            Executed::Unknown,
            1
        ))
    );
    assert_eq!(
        crate::test_support::next_event(&mut node_events).await,
        Some(Event::CancelAttempt {
            attempt: fixture.attempt.clone(),
            reason: "IDLE_TIMEOUT".to_owned(),
        })
    );
}

#[tokio::test]
async fn an_item_that_moved_the_idle_entry_after_the_claim_keeps_the_stream_and_its_entry() {
    let fixture = CallFixture::running_stream(CallSettings::default()).await;
    take_an_item(&fixture).await;
    let (entry, claim) = claim_the_idle_entry(&fixture);
    fixture
        .backend
        .append(
            &up(fixture.call_id),
            StreamItem::Item {
                seq: 2,
                payload: Bytes::from_static(b"b"),
                charged: 1,
            },
        )
        .await
        .expect("the fake takes the second item");
    let moved_to = fixture
        .backend
        .expiry_entry(ExpiryKind::StreamIdle, &idle_subject(&fixture))
        .expect("the item moved the idle entry");
    fixture.backend.take_calls();

    let ended = stream_idle_due(&fixture.backend, &entry, &claim, fixture.call_id)
        .await
        .expect("the stale idle end is handled");

    assert_eq!(ended, StreamEnded::Stale);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Resolve(end_of(ResolveReason::StreamIdle, fixture.call_id)),
            FakeCall::AckExpired {
                kind: ExpiryKind::StreamIdle,
                ids: vec![entry],
            },
        ],
        "a stale end acknowledges the entry it was claimed for"
    );
    assert_eq!(fixture.backend.pending_outcome_of(&fixture.call_id), None);
    assert_eq!(
        fixture
            .backend
            .expiry_entry(ExpiryKind::StreamIdle, &idle_subject(&fixture)),
        Some(moved_to),
        "the entry the item moved stands"
    );
}

#[tokio::test]
async fn a_resolve_the_backend_failed_leaves_the_idle_entry_to_come_due_again() {
    let fixture = CallFixture::running_stream(CallSettings::default()).await;
    take_an_item(&fixture).await;
    let (entry, claim) = claim_the_idle_entry(&fixture);
    fixture
        .backend
        .script_resolves([TransitionReply::NotExecuted]);
    fixture.backend.take_calls();

    let failed = stream_idle_due(&fixture.backend, &entry, &claim, fixture.call_id).await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![FakeCall::Resolve(end_of(
            ResolveReason::StreamIdle,
            fixture.call_id
        ))],
        "nothing was acknowledged"
    );
}

#[tokio::test]
async fn the_streams_of_a_lost_node_are_interrupted_one_by_one() {
    let fixture = CallFixture::running_stream(CallSettings::default()).await;
    fixture.backend.take_calls();

    let interrupted = interrupt_streams_of(&fixture.backend, &fixture.node_id)
        .await
        .expect("the streams of the lost node are interrupted");

    assert_eq!(
        interrupted,
        Interrupted {
            applied: 1,
            stale: 0
        }
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::StreamingCallsOf {
                node_id: fixture.node_id
            },
            FakeCall::Resolve(end_of(
                ResolveReason::StreamInterrupted { detail_code: None },
                fixture.call_id
            )),
        ]
    );
    assert_eq!(
        fixture.backend.pending_outcome_of(&fixture.call_id),
        Some(ended_with(
            fixture.call_id,
            OutcomeCode::StreamInterrupted,
            "",
            Executed::Unknown,
            1
        ))
    );
}

#[tokio::test]
async fn a_stream_that_ended_meanwhile_is_counted_stale_and_is_no_failure() {
    let fixture = CallFixture::running_stream(CallSettings::default()).await;
    fixture.backend.script_resolves([TransitionReply::Stale]);

    let interrupted = interrupt_streams_of(&fixture.backend, &fixture.node_id)
        .await
        .expect("a stale answer is handled");

    assert_eq!(
        interrupted,
        Interrupted {
            applied: 0,
            stale: 1
        }
    );
}

#[tokio::test]
async fn a_node_that_held_no_stream_interrupts_nothing() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    fixture.backend.take_calls();

    let interrupted = interrupt_streams_of(&fixture.backend, &fixture.node_id)
        .await
        .expect("the node held no stream");

    assert_eq!(
        interrupted,
        Interrupted {
            applied: 0,
            stale: 0
        }
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![FakeCall::StreamingCallsOf {
            node_id: fixture.node_id
        }],
        "a unary call is not listed, so nothing is resolved"
    );
}

#[tokio::test]
async fn a_failed_listing_resolves_nothing() {
    let fixture = CallFixture::running_stream(CallSettings::default()).await;
    fixture.backend.fail(FailingMethod::StreamingCallsOf, 1);
    fixture.backend.take_calls();

    let failed = interrupt_streams_of(&fixture.backend, &fixture.node_id).await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![FakeCall::StreamingCallsOf {
            node_id: fixture.node_id
        }]
    );
}

#[tokio::test]
async fn a_resolve_the_backend_failed_stops_the_interruption_with_the_failure() {
    let fixture = CallFixture::running_stream(CallSettings::default()).await;
    fixture
        .backend
        .script_resolves([TransitionReply::NotExecuted]);

    let failed = interrupt_streams_of(&fixture.backend, &fixture.node_id).await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.call_id),
        Some(CallState::Running)
    );
    assert_eq!(fixture.backend.pending_outcome_of(&fixture.call_id), None);
}

const GRACE: std::time::Duration = std::time::Duration::from_secs(5);
const A_MICROSECOND: std::time::Duration = std::time::Duration::from_micros(1);

#[tokio::test(start_paused = true)]
async fn the_streams_of_a_draining_node_are_interrupted_when_their_grace_ends_and_not_before() {
    let fixture = CallFixture::running_stream(CallSettings::default()).await;
    let local = crate::test_support::local_clock();
    fixture.backend.take_calls();
    let draining = interrupt_streams_after(&fixture.backend, &*local, &fixture.node_id, GRACE);
    let scenario = async {
        crate::test_support::until_waiting_on(&local, "the grace").await;
        local
            .advance(GRACE.checked_sub(A_MICROSECOND).expect("longer"))
            .expect("in range");
        assert_eq!(local.sleepers(), 1, "the grace is still waiting, unwoken");
        let early = fixture.backend.take_calls();
        let still_running = fixture.backend.pending_outcome_of(&fixture.call_id);
        local.advance(A_MICROSECOND).expect("in range");
        (early, still_running)
    };

    let (interrupted, (early, pending_early)) = tokio::join!(draining, scenario);

    assert_eq!(
        early,
        Vec::<FakeCall>::new(),
        "nothing asked a microsecond short of the grace"
    );
    assert_eq!(pending_early, None);
    assert_eq!(
        interrupted.expect("the streams are interrupted"),
        Interrupted {
            applied: 1,
            stale: 0
        }
    );
    assert_eq!(
        fixture.backend.pending_outcome_of(&fixture.call_id),
        Some(ended_with(
            fixture.call_id,
            OutcomeCode::StreamInterrupted,
            "",
            Executed::Unknown,
            1
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn a_node_with_no_streams_interrupts_none_when_its_grace_ends() {
    let fixture = CallFixture::running(CallSettings::default()).await;
    let local = crate::test_support::local_clock();
    let draining = interrupt_streams_after(&fixture.backend, &*local, &fixture.node_id, GRACE);
    let scenario = async {
        crate::test_support::until_waiting_on(&local, "the grace").await;
        local.advance(GRACE).expect("in range");
    };

    let (interrupted, ()) = tokio::join!(draining, scenario);

    assert_eq!(
        interrupted.expect("nothing to interrupt"),
        Interrupted {
            applied: 0,
            stale: 0
        }
    );
}

fn too_large() -> Outcome {
    Outcome {
        code: OutcomeCode::Rejected.into(),
        reject_reason: ostrel_gateway_proto::ostrel::gateway::v1::RejectReason::PayloadTooLarge
            .into(),
        detail: "an item is over the limit".to_owned(),
        ..Outcome::default()
    }
}

#[tokio::test]
async fn a_stream_nobody_claimed_that_broke_its_policy_completes_at_once_with_the_outcome_decided()
{
    let fixture = CallFixture::admitted_stream(CallSettings::default()).await;
    fixture.backend.take_calls();

    let ended = end_stream_violating(&fixture.backend, fixture.call_id, too_large())
        .await
        .expect("the violation ends the call");

    assert_eq!(ended, StreamEnded::Applied);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![FakeCall::Resolve(end_of_with(too_large(), fixture.call_id))]
    );
    assert_eq!(
        fixture.backend.outcome_of(&fixture.call_id),
        Some(Outcome {
            executed: Executed::No.into(),
            call_id: fixture.call_id.to_string(),
            ..too_large()
        })
    );
}

fn end_of_with(outcome: Outcome, call_id: CallId) -> Resolve {
    end_of(ResolveReason::StreamViolated { outcome }, call_id)
}

#[tokio::test]
async fn a_running_stream_that_broke_its_policy_stops_its_attempt_for_the_name_of_the_outcome() {
    let fixture = CallFixture::running_stream(CallSettings::default()).await;
    let mut node_events = fixture
        .backend
        .subscribe(&[Channel::Node(fixture.node_id)])
        .await
        .expect("the fake subscribes");

    let ended = end_stream_violating(&fixture.backend, fixture.call_id, too_large())
        .await
        .expect("the violation ends the call");

    assert_eq!(ended, StreamEnded::Applied);
    assert_eq!(
        fixture.backend.pending_outcome_of(&fixture.call_id),
        Some(Outcome {
            executed: Executed::Unknown.into(),
            attempts: 1,
            call_id: fixture.call_id.to_string(),
            ..too_large()
        })
    );
    assert_eq!(
        crate::test_support::next_event(&mut node_events).await,
        Some(Event::CancelAttempt {
            attempt: fixture.attempt.clone(),
            reason: "REJECTED".to_owned(),
        })
    );
    assert_eq!(
        end_stream_violating(&fixture.backend, fixture.call_id, too_large())
            .await
            .expect("a second violation is stale"),
        StreamEnded::Stale
    );
}

#[tokio::test]
async fn an_outcome_that_is_not_a_violation_is_refused_by_the_backend() {
    let fixture = CallFixture::running_stream(CallSettings::default()).await;

    let refused = end_stream_violating(
        &fixture.backend,
        fixture.call_id,
        Outcome {
            code: OutcomeCode::Cancelled.into(),
            ..Outcome::default()
        },
    )
    .await;

    assert!(
        matches!(refused, Err(BackendError::Invalid { .. })),
        "{refused:?}"
    );
    assert_eq!(fixture.backend.pending_outcome_of(&fixture.call_id), None);
}

#[tokio::test]
async fn a_stream_interrupted_for_a_gap_is_resolved_with_the_detail_code_and_one_that_is_not_has_none()
 {
    for (detail, wanted) in [(Some("SEQ_GAP"), Some("SEQ_GAP".to_owned())), (None, None)] {
        let fixture = CallFixture::running_stream(CallSettings::default()).await;

        interrupt_stream(&fixture.backend, fixture.call_id, detail)
            .await
            .expect("the stream is interrupted");

        assert_eq!(
            fixture.backend.take_calls(),
            vec![FakeCall::Resolve(end_of(
                ResolveReason::StreamInterrupted {
                    detail_code: wanted
                },
                fixture.call_id
            ))],
            "{detail:?}"
        );
    }
}
