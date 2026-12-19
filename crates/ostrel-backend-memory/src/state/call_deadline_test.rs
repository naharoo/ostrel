use std::num::NonZeroU32;

use ostrel_backend::types::{
    CallMove, CallState, Event, ExpiryKind, LedTo, Made, Moved, Next, Resolve, ResolveReason,
    ResolveTarget, Transition,
};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use ostrel_backend::types::Channel;

use super::*;
use crate::state::test_support::{
    BEFORE_EXPIRY, attempt, claim_request, create, dispatch_to, drain, due, group, new_call,
    registration, session, ts,
};

fn deadline_of(call_id: CallId) -> Resolve {
    Resolve {
        reason: ResolveReason::Deadline,
        target: ResolveTarget::Call(call_id),
        next: Next::Final,
    }
}

#[test]
fn the_deadline_completes_an_admitted_call_removes_its_entries_and_publishes() {
    let mut state = State::default();
    let call = new_call(&create(), ts(500));
    state.admit(call.clone(), ts(0)).unwrap();
    let mut events = state
        .notifications
        .subscribe(&[Channel::Call(call.call_id)])
        .unwrap();

    let transition = state.resolve(&deadline_of(call.call_id), ts(500)).unwrap();

    assert_eq!(
        transition,
        Transition::Applied(Moved {
            made: Made::New,
            call: CallMove {
                sampled: false,
                trace_id: None,
                led_to: LedTo::Nothing,
                op: create(),
                exchange_pattern:
                    ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern::RequestResponse,
                admitted_at: ts(0),
                left: CallState::Admitted,
                entered: CallState::Completed,
                outcome: Some(Outcome {
                    code: OutcomeCode::DeadlineExceeded.into(),
                    executed: Executed::No.into(),
                    call_id: call.call_id.to_string(),
                    ..Outcome::default()
                }),
            },
            attempts: Vec::new(),
        })
    );
    assert_eq!(
        state
            .calls
            .record(&call.call_id, BEFORE_EXPIRY)
            .map(|record| record.state),
        Some(CallState::Completed)
    );
    assert_eq!(
        drain(&mut events),
        vec![Event::CallChanged {
            call_id: call.call_id,
            state: CallState::Completed,
        }]
    );
    assert_eq!(due(&mut state, ExpiryKind::Dispatch, ts(1_000)), Vec::new());
    assert_eq!(
        due(&mut state, ExpiryKind::CallDeadline, ts(1_000)),
        Vec::new()
    );
}

#[test]
fn the_deadline_of_a_queued_call_deletes_its_invocation_and_queue_entry() {
    let mut state = State::default();
    let call = new_call(&create(), ts(500));
    state.admit(call.clone(), ts(0)).unwrap();
    state
        .dispatch(&call.call_id, &dispatch_to("default", ts(900)), ts(0))
        .unwrap();

    state.resolve(&deadline_of(call.call_id), ts(500)).unwrap();

    assert_eq!(
        state.queues.take(
            &[create()],
            &group("default"),
            &session("s1"),
            NonZeroU32::MIN,
            ts(500)
        ),
        Vec::new()
    );
    assert_eq!(due(&mut state, ExpiryKind::Queue, ts(900)), Vec::new());
    assert_eq!(
        state
            .calls
            .record(&call.call_id, BEFORE_EXPIRY)
            .and_then(|record| record.outcome)
            .map(|outcome: Outcome| outcome.attempts),
        Some(1)
    );
}

#[test]
fn a_stale_deadline_changes_and_publishes_nothing() {
    let mut state = State::default();
    let call = new_call(&create(), ts(500));
    state.admit(call.clone(), ts(0)).unwrap();
    let mut events = state
        .notifications
        .subscribe(&[Channel::Call(call.call_id)])
        .unwrap();

    let transition = state.resolve(&deadline_of(call.call_id), ts(499)).unwrap();

    assert_eq!(transition, Transition::Stale);
    assert_eq!(drain(&mut events), Vec::new());
    assert_eq!(
        due(&mut state, ExpiryKind::CallDeadline, ts(500)),
        vec![ostrel_backend::types::ExpirySubject::Call(call.call_id)]
    );
}

#[test]
fn the_deadline_of_a_running_call_stops_its_attempt_once() {
    let mut state = State::default();
    let r = registration("s1", "default", &[create()]);
    state.membership.register(r.clone(), ts(0)).unwrap();
    let call = new_call(&create(), ts(500));
    state.admit(call.clone(), ts(0)).unwrap();
    state
        .dispatch(&call.call_id, &dispatch_to("default", ts(400)), ts(0))
        .unwrap();
    state
        .claim(claim_request(&r, "claim-1", 1), ts(10))
        .unwrap();
    let mut node = state
        .notifications
        .subscribe(&[Channel::Node(r.node_id)])
        .unwrap();

    let transition = state.resolve(&deadline_of(call.call_id), ts(500)).unwrap();

    assert!(matches!(transition, Transition::Applied(_)));
    let record = state.calls.record(&call.call_id, BEFORE_EXPIRY).unwrap();
    assert_eq!(
        (
            record.state,
            record
                .branches
                .iter()
                .map(|branch| branch.pending_outcome.as_ref().map(Outcome::code))
                .collect::<Vec<_>>()
        ),
        (
            CallState::Running,
            vec![Some(OutcomeCode::DeadlineExceeded)]
        )
    );
    assert_eq!(
        drain(&mut node),
        vec![Event::CancelAttempt {
            attempt: attempt(call.call_id, 1),
            reason: "DEADLINE".to_owned(),
        }]
    );
    assert_eq!(
        due(&mut state, ExpiryKind::CallDeadline, ts(500)),
        Vec::new()
    );
    assert_eq!(
        state.resolve(&deadline_of(call.call_id), ts(501)),
        Ok(Transition::Stale)
    );
}
