use std::num::NonZeroU32;

use ostrel_backend::types::{
    CallMove, CallState, Event, ExpirySubject, LedTo, Made, Moved, QueueGroup,
};
use ostrel_gateway_proto::identifiers::CallId;

use super::*;
use crate::state::test_support::{
    attempt, create, dispatch_to, drain, due, group, new_call, session, ts,
};

#[test]
fn dispatching_enqueues_the_invocation_swaps_the_watchdog_for_a_queue_entry_and_publishes() {
    let mut state = State::default();
    let call = new_call(&create(), ts(500));
    state.admit(call.clone(), ts(0)).unwrap();
    let queue = Channel::Queue {
        op: create(),
        group: QueueGroup::Group(group("default")),
    };
    let mut events = state
        .notifications
        .subscribe(&[queue, Channel::Call(call.call_id)])
        .unwrap();

    let transition = state
        .dispatch(&call.call_id, &dispatch_to("default", ts(300)), ts(0))
        .unwrap();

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
                entered: CallState::Queued,
                outcome: None,
            },
            attempts: Vec::new(),
        })
    );
    assert_eq!(
        drain(&mut events),
        vec![
            Event::Enqueued {
                op: create(),
                group: QueueGroup::Group(group("default")),
            },
            Event::CallChanged {
                call_id: call.call_id,
                state: CallState::Queued,
            },
        ]
    );
    assert_eq!(due(&mut state, ExpiryKind::Dispatch, ts(1_000)), Vec::new());
    assert_eq!(due(&mut state, ExpiryKind::Queue, ts(299)), Vec::new());
    assert_eq!(
        due(&mut state, ExpiryKind::Queue, ts(300)),
        vec![ExpirySubject::Attempt(attempt(call.call_id, 1))]
    );
    assert_eq!(
        state
            .queues
            .take(
                &[create()],
                &group("default"),
                &session("s1"),
                NonZeroU32::MIN,
                ts(0)
            )
            .iter()
            .map(|queued| queued.attempt_ref.clone())
            .collect::<Vec<_>>(),
        vec![attempt(call.call_id, 1)]
    );
}

#[test]
fn a_stale_dispatch_enqueues_and_publishes_nothing() {
    let mut state = State::default();
    let unknown = CallId::generate();
    let mut events = state
        .notifications
        .subscribe(&[Channel::Call(unknown)])
        .unwrap();

    let transition = state
        .dispatch(&unknown, &dispatch_to("default", ts(300)), ts(0))
        .unwrap();

    assert_eq!(transition, Transition::Stale);
    assert_eq!(drain(&mut events), Vec::new());
    assert_eq!(due(&mut state, ExpiryKind::Queue, ts(300)), Vec::new());
}

#[test]
fn a_rejected_dispatch_keeps_the_watchdog() {
    let mut state = State::default();
    let call = new_call(&create(), ts(500));
    state.admit(call.clone(), ts(0)).unwrap();

    let error = state
        .dispatch(
            &call.call_id,
            &DispatchSpec {
                collect: Some(ostrel_backend::types::CollectRule::All),
                ..dispatch_to("default", ts(300))
            },
            ts(0),
        )
        .unwrap_err();

    assert_eq!(
        error,
        QueueCallError::Collect {
            call_id: call.call_id
        }
    );
    assert_eq!(
        due(&mut state, ExpiryKind::Dispatch, ts(1_000)),
        vec![ExpirySubject::Call(call.call_id)]
    );
}

#[test]
fn dispatching_a_waiting_call_queues_it_and_removes_its_wait_entry() {
    let mut state = State::default();
    let call = new_call(&create(), ts(500));
    state.admit(call.clone(), ts(0)).unwrap();
    state.wait(&call.call_id, ts(200), None, ts(0)).unwrap();

    let transition = state
        .dispatch(&call.call_id, &dispatch_to("default", ts(300)), ts(0))
        .unwrap();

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
                left: CallState::Waiting,
                entered: CallState::Queued,
                outcome: None,
            },
            attempts: Vec::new(),
        })
    );
    assert_eq!(due(&mut state, ExpiryKind::Wait, ts(1_000)), Vec::new());
    assert_eq!(
        due(&mut state, ExpiryKind::Queue, ts(300)),
        vec![ExpirySubject::Attempt(attempt(call.call_id, 1))]
    );
    assert_eq!(
        state
            .dispatch(&call.call_id, &dispatch_to("default", ts(300)), ts(0))
            .unwrap(),
        Transition::Stale,
        "a dispatch sent again finds the call queued"
    );
}
