use std::num::NonZeroU32;

use ostrel_backend::types::{CallState, Event, Next, ResolveReason, ResolveTarget};
use ostrel_proto::identifiers::{Branch, CallId};
use ostrel_proto::ostrel::gateway::v1::Outcome;

use ostrel_backend::types::Channel;

use super::*;
use crate::state::test_support::{
    attempt, claim_request, create, dispatch_to, drain, due, group, new_call, registration, ts,
};

fn deadline_of(call_id: CallId) -> Resolve {
    Resolve {
        reason: ResolveReason::Deadline,
        target: ResolveTarget::Call(call_id),
        next: Next::Final,
    }
}

fn not_implemented() -> MemoryBackendError {
    MemoryBackendError::NotImplemented { method: "resolve" }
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

    assert_eq!(transition, Transition::Applied);
    assert_eq!(
        state.calls.record(&call.call_id).map(|record| record.state),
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
        .dispatch(&call.call_id, &dispatch_to("default", ts(900)))
        .unwrap();

    state.resolve(&deadline_of(call.call_id), ts(500)).unwrap();

    assert_eq!(
        state
            .queues
            .take(&[create()], &group("default"), NonZeroU32::MIN, ts(500)),
        Vec::new()
    );
    assert_eq!(due(&mut state, ExpiryKind::Queue, ts(900)), Vec::new());
    assert_eq!(
        state
            .calls
            .record(&call.call_id)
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
fn the_deadline_of_a_running_call_is_not_implemented_yet() {
    let mut state = State::default();
    let r = registration("s1", "default", &[create()]);
    state.membership.register(r.clone(), ts(0)).unwrap();
    let call = new_call(&create(), ts(500));
    state.admit(call.clone(), ts(0)).unwrap();
    state
        .dispatch(&call.call_id, &dispatch_to("default", ts(400)))
        .unwrap();
    state
        .claim(claim_request(&r, "claim-1", 1), ts(10))
        .unwrap();

    let error = state
        .resolve(&deadline_of(call.call_id), ts(500))
        .unwrap_err();

    assert_eq!(error, not_implemented());
    assert_eq!(
        state.calls.record(&call.call_id).map(|record| record.state),
        Some(CallState::Running)
    );
}

#[test]
fn every_other_resolution_is_not_implemented_yet() {
    let mut state = State::default();
    let call_id = CallId::generate();
    let others = [
        Resolve {
            reason: ResolveReason::QueueExpired,
            ..deadline_of(call_id)
        },
        Resolve {
            target: ResolveTarget::Branch {
                call_id,
                branch: Branch::Unicast,
            },
            ..deadline_of(call_id)
        },
        Resolve {
            target: ResolveTarget::Attempt(attempt(call_id, 1)),
            ..deadline_of(call_id)
        },
        Resolve {
            next: Next::RetryAt(ts(10)),
            ..deadline_of(call_id)
        },
    ];

    for other in others {
        assert_eq!(state.resolve(&other, ts(0)), Err(not_implemented()));
    }
}
