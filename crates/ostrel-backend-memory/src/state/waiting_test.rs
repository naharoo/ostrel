use ostrel_backend::BackendError;
use ostrel_backend::types::{
    CallMove, CallSelector, CallState, CancelRequest, Channel, Event, ExpiryKind, ExpirySubject,
    LedTo, Made, Moved, Transition,
};
use ostrel_gateway_proto::identifiers::CallId;

use super::*;
use crate::state::test_support::{BEFORE_EXPIRY, create, dispatch_to, drain, due, new_call, ts};

fn waited(made: Made, left: CallState, entered: CallState) -> Transition {
    Transition::Applied(Moved {
        made,
        call: CallMove {
            sampled: false,
            trace_id: None,
            led_to: LedTo::Nothing,
            op: create(),
            exchange_pattern:
                ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern::RequestResponse,
            admitted_at: ts(0),
            left,
            entered,
            outcome: None,
        },
        attempts: Vec::new(),
    })
}

fn admitted_by_500() -> (State, CallId) {
    let mut state = State::default();
    let call = new_call(&create(), ts(500));
    state.admit(call.clone(), ts(0)).unwrap();
    (state, call.call_id)
}

#[test]
fn waiting_moves_an_admitted_call_swaps_the_watchdog_for_a_wait_entry_and_publishes() {
    let (mut state, call_id) = admitted_by_500();
    let mut events = state
        .notifications
        .subscribe(&[Channel::Call(call_id)])
        .unwrap();

    let transition = state.wait(&call_id, ts(300), None, ts(10)).unwrap();

    assert_eq!(
        transition,
        waited(Made::New, CallState::Admitted, CallState::Waiting)
    );
    assert_eq!(
        drain(&mut events),
        vec![Event::CallChanged {
            call_id,
            state: CallState::Waiting,
        }]
    );
    let record = state.calls.record(&call_id, BEFORE_EXPIRY).unwrap();
    assert_eq!(
        (record.state, record.wait_until),
        (CallState::Waiting, Some(ts(300)))
    );
    assert_eq!(due(&mut state, ExpiryKind::Dispatch, ts(1_000)), Vec::new());
    assert_eq!(due(&mut state, ExpiryKind::Wait, ts(299)), Vec::new());
    assert_eq!(
        due(&mut state, ExpiryKind::Wait, ts(300)),
        vec![ExpirySubject::Call(call_id)]
    );
}

#[test]
fn a_recheck_is_when_the_entry_is_due_and_the_end_of_the_wait_stays() {
    let (mut state, call_id) = admitted_by_500();

    state
        .wait(&call_id, ts(300), Some(ts(100)), ts(10))
        .unwrap();

    assert_eq!(due(&mut state, ExpiryKind::Wait, ts(99)), Vec::new());
    assert_eq!(
        due(&mut state, ExpiryKind::Wait, ts(100)),
        vec![ExpirySubject::Call(call_id)]
    );
    assert_eq!(
        state
            .calls
            .record(&call_id, BEFORE_EXPIRY)
            .and_then(|record| record.wait_until),
        Some(ts(300))
    );
}

#[test]
fn rescheduling_moves_the_entry_even_while_a_reaper_holds_it_and_the_same_request_again_is_a_replay()
 {
    let (mut state, call_id) = admitted_by_500();
    state
        .wait(&call_id, ts(300), Some(ts(100)), ts(10))
        .unwrap();
    assert_eq!(
        due(&mut state, ExpiryKind::Wait, ts(100)),
        vec![ExpirySubject::Call(call_id)],
        "a reaper claims the entry, hiding it until 101"
    );

    let replay = state
        .wait(&call_id, ts(300), Some(ts(100)), ts(100))
        .unwrap();

    assert_eq!(
        replay,
        waited(Made::Replay, CallState::Waiting, CallState::Waiting)
    );
    assert_eq!(
        due(&mut state, ExpiryKind::Wait, ts(100)),
        Vec::new(),
        "a replay changes nothing: the entry stays hidden"
    );

    let rescheduled = state
        .wait(&call_id, ts(300), Some(ts(150)), ts(100))
        .unwrap();

    assert_eq!(
        rescheduled,
        waited(Made::New, CallState::Waiting, CallState::Waiting)
    );
    assert_eq!(due(&mut state, ExpiryKind::Wait, ts(149)), Vec::new());
    assert_eq!(
        due(&mut state, ExpiryKind::Wait, ts(150)),
        vec![ExpirySubject::Call(call_id)]
    );
}

#[test]
fn a_recheck_after_the_end_of_the_wait_is_refused_before_the_call_is_looked_up() {
    let mut state = State::default();
    let unknown = CallId::generate();

    let error = state
        .wait(&unknown, ts(300), Some(ts(301)), ts(10))
        .unwrap_err();

    assert_eq!(
        error,
        WaitError::RecheckAfterEnd {
            call_id: unknown,
            until: ts(300),
            recheck_at: ts(301),
        }
    );
    assert!(matches!(
        BackendError::from(error),
        BackendError::Invalid { .. }
    ));
}

#[test]
fn a_wait_beyond_the_deadline_is_refused_and_changes_nothing() {
    let (mut state, call_id) = admitted_by_500();

    let error = state.wait(&call_id, ts(501), None, ts(10)).unwrap_err();

    assert_eq!(
        error,
        WaitError::BeyondDeadline {
            call_id,
            until: ts(501),
            deadline: ts(500),
        }
    );
    assert!(matches!(
        BackendError::from(error),
        BackendError::Invalid { .. }
    ));
    assert_eq!(
        state
            .calls
            .record(&call_id, BEFORE_EXPIRY)
            .map(|record| (record.state, record.wait_until)),
        Some((CallState::Admitted, None))
    );
    assert_eq!(
        due(&mut state, ExpiryKind::Dispatch, ts(1_000)),
        vec![ExpirySubject::Call(call_id)],
        "the watchdog stays"
    );
    assert_eq!(
        state.wait(&call_id, ts(500), None, ts(10)),
        Ok(waited(Made::New, CallState::Admitted, CallState::Waiting)),
        "a wait that ends with the deadline is allowed"
    );
}

#[test]
fn only_an_admitted_or_waiting_call_can_wait() {
    let mut state = State::default();
    let queued = new_call(&create(), ts(500));
    state.admit(queued.clone(), ts(0)).unwrap();
    state
        .dispatch(&queued.call_id, &dispatch_to("default", ts(300)), ts(0))
        .unwrap();
    let cancelled = new_call(&create(), ts(500));
    state.admit(cancelled.clone(), ts(0)).unwrap();
    state
        .cancel(
            &CallSelector::CallId(cancelled.call_id),
            CancelRequest {
                reason: "caller gave up".to_owned(),
                by: "client-a".to_owned(),
            },
            ts(1),
        )
        .unwrap();

    for call_id in [queued.call_id, cancelled.call_id, CallId::generate()] {
        assert_eq!(
            state.wait(&call_id, ts(300), None, ts(10)),
            Ok(Transition::Stale)
        );
    }
    assert_eq!(due(&mut state, ExpiryKind::Wait, ts(1_000)), Vec::new());
}
