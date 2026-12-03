use std::num::NonZeroU32;

use ostrel_backend::types::{Channel, Event, ExpiryKind, ExpirySubject};
use ostrel_proto::identifiers::CallId;

use super::*;
use crate::state::expiry::{attempt_entry, call_entry};
use crate::state::test_support::{attempt, create, drain, due, group, ts};

const EVERY_ATTEMPT_KIND: [ExpiryKind; 4] = [
    ExpiryKind::AttemptLease,
    ExpiryKind::AttemptTimeout,
    ExpiryKind::Progress,
    ExpiryKind::StopGrace,
];

/// A state with every attempt entry of `attempt_ref` and the call's Dispatch and CallDeadline entries scheduled
/// at 100.
fn with_entries(attempt_ref: &AttemptRef) -> State {
    let mut state = State::default();
    for kind in EVERY_ATTEMPT_KIND {
        state
            .expiry
            .schedule(attempt_entry(kind, attempt_ref), ts(100));
    }
    for kind in [ExpiryKind::Dispatch, ExpiryKind::CallDeadline] {
        state
            .expiry
            .schedule(call_entry(kind, attempt_ref.call_id), ts(100));
    }
    state
}

fn due_kinds(state: &mut State, kinds: &[ExpiryKind]) -> Vec<ExpiryKind> {
    kinds
        .iter()
        .filter(|kind| !due(state, **kind, ts(100)).is_empty())
        .copied()
        .collect()
}

#[test]
fn dequeuing_deletes_the_invocation_and_its_queue_entry() {
    let call_id = CallId::generate();
    let queued = QueuedInvocation {
        op: create(),
        group: group("default"),
        attempt_ref: attempt(call_id, 1),
    };
    let mut state = State::default();
    state.queues.enqueue(queued.clone(), ts(500));
    state.expiry.schedule(
        attempt_entry(ExpiryKind::Queue, &queued.attempt_ref),
        ts(100),
    );

    state.apply_call_effects(
        call_id,
        CallEffects {
            dequeued: Some(queued),
            ..CallEffects::default()
        },
    );

    assert_eq!(
        state
            .queues
            .take(&[create()], &group("default"), NonZeroU32::MIN, ts(0)),
        Vec::new()
    );
    assert_eq!(due(&mut state, ExpiryKind::Queue, ts(100)), Vec::new());
}

#[test]
fn a_stopped_attempt_loses_its_timers_keeps_its_lease_and_gets_its_stop_grace() {
    let attempt_ref = attempt(CallId::generate(), 1);
    let mut state = with_entries(&attempt_ref);
    state
        .expiry
        .remove(&attempt_entry(ExpiryKind::StopGrace, &attempt_ref));

    state.apply_call_effects(
        attempt_ref.call_id,
        CallEffects {
            stopped: vec![StoppedAttempt {
                attempt_ref: attempt_ref.clone(),
                stop_grace_due: Some(ts(300)),
            }],
            ..CallEffects::default()
        },
    );

    assert_eq!(
        due_kinds(&mut state, &EVERY_ATTEMPT_KIND),
        vec![ExpiryKind::AttemptLease]
    );
    assert_eq!(
        due(&mut state, ExpiryKind::StopGrace, ts(300)),
        vec![ExpirySubject::Attempt(attempt_ref)]
    );
}

#[test]
fn a_stopped_attempt_without_a_stop_grace_gets_no_stop_grace_entry() {
    let attempt_ref = attempt(CallId::generate(), 1);
    let mut state = State::default();

    state.apply_call_effects(
        attempt_ref.call_id,
        CallEffects {
            stopped: vec![StoppedAttempt {
                attempt_ref,
                stop_grace_due: None,
            }],
            ..CallEffects::default()
        },
    );

    assert_eq!(
        due(&mut state, ExpiryKind::StopGrace, ts(i64::MAX)),
        Vec::new()
    );
}

#[test]
fn a_cancel_notice_goes_to_the_node_of_the_attempt() {
    let attempt_ref = attempt(CallId::generate(), 1);
    let node_id = NodeId::generate();
    let mut state = State::default();
    let mut node = state
        .notifications
        .subscribe(&[Channel::Node(node_id)])
        .unwrap();

    state.apply_call_effects(
        attempt_ref.call_id,
        CallEffects {
            cancels: vec![CancelNotice {
                attempt_ref: attempt_ref.clone(),
                node_id,
                reason: "caller gave up".to_owned(),
            }],
            ..CallEffects::default()
        },
    );

    assert_eq!(
        drain(&mut node),
        vec![Event::CancelAttempt {
            attempt: attempt_ref,
            reason: "caller gave up".to_owned(),
        }]
    );
}

#[test]
fn an_ended_attempt_loses_every_entry() {
    let attempt_ref = attempt(CallId::generate(), 1);
    let mut state = with_entries(&attempt_ref);

    state.apply_call_effects(
        attempt_ref.call_id,
        CallEffects {
            ended: vec![attempt_ref.clone()],
            ..CallEffects::default()
        },
    );

    assert_eq!(due_kinds(&mut state, &EVERY_ATTEMPT_KIND), Vec::new());
    assert_eq!(
        due_kinds(
            &mut state,
            &[ExpiryKind::Dispatch, ExpiryKind::CallDeadline]
        ),
        vec![ExpiryKind::Dispatch, ExpiryKind::CallDeadline],
        "ending an attempt leaves the call's own entries"
    );
}

#[test]
fn a_completed_call_loses_its_dispatch_and_deadline_entries_and_is_published() {
    let attempt_ref = attempt(CallId::generate(), 1);
    let mut state = with_entries(&attempt_ref);
    let mut events = state
        .notifications
        .subscribe(&[Channel::Call(attempt_ref.call_id)])
        .unwrap();

    state.apply_call_effects(
        attempt_ref.call_id,
        CallEffects {
            changed: Some(CallState::Completed),
            ..CallEffects::default()
        },
    );

    assert_eq!(
        due_kinds(
            &mut state,
            &[ExpiryKind::Dispatch, ExpiryKind::CallDeadline]
        ),
        Vec::new()
    );
    assert_eq!(
        drain(&mut events),
        vec![Event::CallChanged {
            call_id: attempt_ref.call_id,
            state: CallState::Completed,
        }]
    );
}

#[test]
fn a_running_call_is_published_and_keeps_its_entries() {
    let attempt_ref = attempt(CallId::generate(), 1);
    let mut state = with_entries(&attempt_ref);
    let mut events = state
        .notifications
        .subscribe(&[Channel::Call(attempt_ref.call_id)])
        .unwrap();

    state.apply_call_effects(
        attempt_ref.call_id,
        CallEffects {
            changed: Some(CallState::Running),
            ..CallEffects::default()
        },
    );

    assert_eq!(
        drain(&mut events),
        vec![Event::CallChanged {
            call_id: attempt_ref.call_id,
            state: CallState::Running,
        }]
    );
    assert_eq!(
        due_kinds(
            &mut state,
            &[ExpiryKind::Dispatch, ExpiryKind::CallDeadline]
        ),
        vec![ExpiryKind::Dispatch, ExpiryKind::CallDeadline]
    );
}

#[test]
fn a_handled_deadline_loses_its_entry_only() {
    let attempt_ref = attempt(CallId::generate(), 1);
    let mut state = with_entries(&attempt_ref);
    let mut events = state
        .notifications
        .subscribe(&[Channel::Call(attempt_ref.call_id)])
        .unwrap();

    state.apply_call_effects(
        attempt_ref.call_id,
        CallEffects {
            deadline_handled: true,
            ..CallEffects::default()
        },
    );

    assert_eq!(
        due_kinds(
            &mut state,
            &[ExpiryKind::Dispatch, ExpiryKind::CallDeadline]
        ),
        vec![ExpiryKind::Dispatch]
    );
    assert_eq!(drain(&mut events), Vec::new(), "nothing changed to publish");
}
