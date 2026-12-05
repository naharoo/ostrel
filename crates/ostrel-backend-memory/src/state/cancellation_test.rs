use std::num::NonZeroU32;

use ostrel_backend::types::{CallState, Channel, Event, ExpiryKind};
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use super::*;
use crate::state::test_support::{
    BEFORE_EXPIRY, attempt, create, dispatch_to, drain, due, group, new_call, run, session, ts,
};

fn request(reason: &str) -> CancelRequest {
    CancelRequest {
        reason: reason.to_owned(),
        by: "client-a".to_owned(),
    }
}

#[test]
fn cancelling_by_idempotency_key_needs_deduplication() {
    let mut state = State::default();
    let by_key = CallSelector::IdempotencyKey {
        op: create(),
        scope: "client-a".to_owned(),
        key: "order-42".to_owned(),
    };

    assert_eq!(
        state.cancel(&by_key, request("stop"), ts(0)),
        Err(CancelError::Unsupported {
            feature: UnsupportedFeature::Dedup,
        })
    );
}

#[test]
fn a_reason_longer_than_256_characters_is_rejected_before_anything_changes() {
    let mut state = State::default();
    let call = new_call(&create(), ts(5_000));
    state.admit(call.clone(), ts(0)).unwrap();

    let rejected = state.cancel(
        &CallSelector::CallId(call.call_id),
        request(&"é".repeat(257)),
        ts(1),
    );

    assert_eq!(
        rejected,
        Err(CancelError::Reason(CancelReasonError::TooLong {
            characters: 257
        }))
    );
    assert_eq!(
        state
            .calls
            .record(&call.call_id, BEFORE_EXPIRY)
            .map(|record| record.state),
        Some(CallState::Admitted)
    );
}

#[test]
fn a_reason_of_256_characters_is_accepted() {
    let mut state = State::default();
    let call = new_call(&create(), ts(5_000));
    state.admit(call.clone(), ts(0)).unwrap();

    let cancelled = state.cancel(
        &CallSelector::CallId(call.call_id),
        request(&"é".repeat(256)),
        ts(1),
    );

    assert!(
        matches!(cancelled, Ok(CancelResult::Finished { call_id: b_call_id, outcome: b_outcome, .. }) if b_call_id == call.call_id && b_outcome == Outcome {
            code: OutcomeCode::Cancelled.into(),
            executed: Executed::No.into(),
            call_id: call.call_id.to_string(),
            ..Outcome::default()
        })
    );
}

#[test]
fn cancel_errors_say_what_is_wrong_and_keep_their_backend_error() {
    assert_eq!(
        CancelError::Reason(CancelReasonError::TooLong { characters: 257 }).to_string(),
        "a cancel reason has 257 characters, more than 256"
    );
    assert!(matches!(
        BackendError::from(CancelError::Reason(CancelReasonError::TooLong { characters: 257 })),
        BackendError::Invalid { detail } if detail == "a cancel reason has 257 characters, more than 256"
    ));
    assert!(matches!(
        BackendError::from(CancelError::Unsupported {
            feature: UnsupportedFeature::Dedup
        }),
        BackendError::Internal { source }
            if source.downcast_ref::<MemoryBackendError>()
                == Some(&MemoryBackendError::Unsupported {
                    feature: UnsupportedFeature::Dedup
                })
    ));
}

#[test]
fn an_unknown_call_is_not_found() {
    let mut state = State::default();

    assert_eq!(
        state.cancel(
            &CallSelector::CallId(CallId::generate()),
            request("stop"),
            ts(0)
        ),
        Ok(CancelResult::NotFound)
    );
}

#[test]
fn cancelling_a_queued_call_deletes_its_invocation_and_entries_and_publishes() {
    let mut state = State::default();
    let call = new_call(&create(), ts(5_000));
    state.admit(call.clone(), ts(0)).unwrap();
    state
        .dispatch(&call.call_id, &dispatch_to("default", ts(4_000)), ts(0))
        .unwrap();
    let mut events = state
        .notifications
        .subscribe(&[Channel::Call(call.call_id)])
        .unwrap();

    let cancelled = state
        .cancel(&CallSelector::CallId(call.call_id), request("stop"), ts(1))
        .unwrap();

    assert!(
        matches!(cancelled, CancelResult::Finished { call_id: b_call_id, outcome: b_outcome, .. } if b_call_id == call.call_id && b_outcome == Outcome {
            code: OutcomeCode::Cancelled.into(),
            executed: Executed::No.into(),
            attempts: 1,
            call_id: call.call_id.to_string(),
            ..Outcome::default()
        })
    );
    assert_eq!(
        state.queues.take(
            &[create()],
            &group("default"),
            &session("s1"),
            NonZeroU32::MIN,
            ts(1)
        ),
        Vec::new()
    );
    assert_eq!(due(&mut state, ExpiryKind::Queue, ts(4_000)), Vec::new());
    assert_eq!(
        due(&mut state, ExpiryKind::CallDeadline, ts(5_000)),
        Vec::new()
    );
    assert_eq!(
        drain(&mut events),
        vec![Event::CallChanged {
            call_id: call.call_id,
            state: CallState::Completed,
        }]
    );
}

#[test]
fn cancelling_a_running_call_tells_the_node_of_its_attempt() {
    let mut state = State::default();
    let call = new_call(&create(), ts(5_000));
    let responder = run(&mut state, &call);
    let mut node = state
        .notifications
        .subscribe(&[Channel::Node(responder.node_id)])
        .unwrap();

    let cancelled = state
        .cancel(&CallSelector::CallId(call.call_id), request("stop"), ts(20))
        .unwrap();

    assert!(
        matches!(cancelled, CancelResult::Stopping { call_id: b_call_id, .. } if b_call_id == call.call_id)
    );
    assert_eq!(
        drain(&mut node),
        vec![Event::CancelAttempt {
            attempt: attempt(call.call_id, 1),
            reason: "stop".to_owned(),
        }]
    );
    assert_eq!(
        state
            .calls
            .record(&call.call_id, BEFORE_EXPIRY)
            .and_then(|record| record.cancel),
        Some(CancelMark {
            requested_at: ts(20),
            reason: "stop".to_owned(),
            by: "client-a".to_owned(),
        })
    );
}
