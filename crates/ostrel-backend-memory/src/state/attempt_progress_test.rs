use std::num::NonZeroU64;
use std::time::Duration;

use ostrel_backend::types::{
    CallState, Channel, Event, ExpiryKind, ExpirySubject, NewCall, ReportId, ReportedProgress,
};
use ostrel_gateway_proto::identifiers::{AttemptRef, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::Progress;
use ostrel_values::NodeId;

use super::*;
use crate::state::test_support::{
    BEFORE_EXPIRY, CLAIMED_AT, LEASE_ENDS, attempt, create, drain, due, new_call, run, session, ts,
};

fn heartbeat(attempt_ref: AttemptRef, lease_ttl: Duration) -> AttemptProgress {
    AttemptProgress {
        attempt_ref,
        session_id: session("s1"),
        node_id: NodeId::generate(),
        lease_ttl,
        progress: None,
    }
}

fn report(heartbeat: AttemptProgress) -> AttemptProgress {
    numbered(heartbeat, 1)
}

fn numbered(heartbeat: AttemptProgress, id: u64) -> AttemptProgress {
    AttemptProgress {
        progress: Some(ReportedProgress {
            id: ReportId::from_nonzero(NonZeroU64::new(id).unwrap()),
            progress: Progress {
                percent: Some(50),
                message: "half".to_owned(),
                at: None,
            },
        }),
        ..heartbeat
    }
}

fn stamped_at(micros: i64) -> Progress {
    Progress {
        percent: Some(50),
        message: "half".to_owned(),
        at: Some(ts(micros).into()),
    }
}

fn recorded(state: &State, call_id: CallId) -> Option<Progress> {
    state
        .calls
        .record(&call_id, BEFORE_EXPIRY)
        .and_then(|record| record.progress)
}

/// A call whose progress interval is 1 ms, a thousand microseconds of test time.
fn reporting_call() -> NewCall {
    let mut call = new_call(&create(), ts(50_000));
    call.record.policy.as_mut().unwrap().progress_interval_ms = Some(1);
    call
}

#[test]
fn an_unusable_lease_ttl_renews_nothing() {
    let mut state = State::default();
    let call = new_call(&create(), ts(5_000));
    run(&mut state, &call);
    let before = state.calls.record(&call.call_id, BEFORE_EXPIRY);

    let rejected = state.progress(
        &[
            heartbeat(attempt(call.call_id, 1), Duration::from_micros(500)),
            heartbeat(attempt(call.call_id, 1), Duration::ZERO),
        ],
        ts(20),
    );

    assert_eq!(rejected, Err(TtlError::Zero));
    assert_eq!(state.calls.record(&call.call_id, BEFORE_EXPIRY), before);
    assert_eq!(
        due(&mut state, ExpiryKind::AttemptLease, ts(LEASE_ENDS)),
        vec![ExpirySubject::Attempt(attempt(call.call_id, 1))]
    );
}

#[test]
fn states_come_one_per_entry_in_order() {
    let mut state = State::default();
    let call = new_call(&create(), ts(5_000));
    run(&mut state, &call);

    let states = state.progress(
        &[
            heartbeat(attempt(CallId::generate(), 1), Duration::from_micros(500)),
            heartbeat(attempt(call.call_id, 1), Duration::from_micros(500)),
        ],
        ts(20),
    );

    assert_eq!(states, Ok(vec![AttemptState::Gone, AttemptState::Running]));
}

#[test]
fn a_heartbeat_moves_the_attempt_lease_entry_and_publishes_nothing() {
    let mut state = State::default();
    let call = new_call(&create(), ts(5_000));
    run(&mut state, &call);
    let mut events = state
        .notifications
        .subscribe(&[Channel::Call(call.call_id)])
        .unwrap();

    state
        .progress(
            &[heartbeat(
                attempt(call.call_id, 1),
                Duration::from_micros(500),
            )],
            ts(20),
        )
        .unwrap();

    assert_eq!(
        due(&mut state, ExpiryKind::AttemptLease, ts(519)),
        Vec::new()
    );
    assert_eq!(
        due(&mut state, ExpiryKind::AttemptLease, ts(520)),
        vec![ExpirySubject::Attempt(attempt(call.call_id, 1))]
    );
    assert_eq!(drain(&mut events), Vec::new());
}

#[test]
fn a_heartbeat_leaves_the_progress_entry_where_it_was() {
    let mut state = State::default();
    let call = reporting_call();
    run(&mut state, &call);

    let states = state.progress(
        &[heartbeat(
            attempt(call.call_id, 1),
            Duration::from_micros(5_000),
        )],
        ts(50),
    );

    assert_eq!(states, Ok(vec![AttemptState::Running]));
    assert_eq!(
        due(&mut state, ExpiryKind::Progress, ts(CLAIMED_AT + 1_000)),
        vec![ExpirySubject::Attempt(attempt(call.call_id, 1))]
    );
}

#[test]
fn a_report_moves_the_progress_entry_and_is_published() {
    let mut state = State::default();
    let call = reporting_call();
    run(&mut state, &call);
    let mut events = state
        .notifications
        .subscribe(&[Channel::Call(call.call_id)])
        .unwrap();

    state
        .progress(
            &[report(heartbeat(
                attempt(call.call_id, 1),
                Duration::from_micros(5_000),
            ))],
            ts(50),
        )
        .unwrap();

    assert_eq!(due(&mut state, ExpiryKind::Progress, ts(1_049)), Vec::new());
    assert_eq!(
        due(&mut state, ExpiryKind::Progress, ts(1_050)),
        vec![ExpirySubject::Attempt(attempt(call.call_id, 1))]
    );
    assert_eq!(
        drain(&mut events),
        vec![Event::CallChanged {
            call_id: call.call_id,
            state: CallState::Running,
        }]
    );
}

#[test]
fn a_report_is_stamped_with_the_time_it_is_recorded_whatever_time_it_carries() {
    let mut state = State::default();
    let call = reporting_call();
    run(&mut state, &call);
    let mut entry = report(heartbeat(
        attempt(call.call_id, 1),
        Duration::from_micros(5_000),
    ));
    entry.progress.as_mut().unwrap().progress.at = Some(ts(3).into());

    state.progress(&[entry], ts(60)).unwrap();

    assert_eq!(recorded(&state, call.call_id), Some(stamped_at(60)));
}

#[test]
fn a_report_of_equal_content_and_another_id_is_stamped_again() {
    let mut state = State::default();
    let call = reporting_call();
    run(&mut state, &call);
    let beat = heartbeat(attempt(call.call_id, 1), Duration::from_micros(5_000));

    state
        .progress(&[numbered(beat.clone(), 1)], ts(60))
        .unwrap();
    state.progress(&[numbered(beat, 2)], ts(70)).unwrap();

    assert_eq!(recorded(&state, call.call_id), Some(stamped_at(70)));
}

#[test]
fn an_entry_sent_again_keeps_its_first_time_renews_the_lease_and_rearms_nothing() {
    let mut state = State::default();
    let call = reporting_call();
    run(&mut state, &call);
    let mut events = state
        .notifications
        .subscribe(&[Channel::Call(call.call_id)])
        .unwrap();
    let entry = report(heartbeat(
        attempt(call.call_id, 1),
        Duration::from_micros(5_000),
    ));
    state
        .progress(std::slice::from_ref(&entry), ts(60))
        .unwrap();
    drain(&mut events);

    state
        .progress(std::slice::from_ref(&entry), ts(70))
        .unwrap();

    assert_eq!(recorded(&state, call.call_id), Some(stamped_at(60)));
    assert_eq!(due(&mut state, ExpiryKind::Progress, ts(1_059)), Vec::new());
    assert_eq!(
        due(&mut state, ExpiryKind::Progress, ts(1_060)),
        vec![ExpirySubject::Attempt(attempt(call.call_id, 1))]
    );
    assert_eq!(drain(&mut events), Vec::new());
}

#[test]
fn an_entry_whose_report_another_replaced_is_recorded_as_a_new_report() {
    let mut state = State::default();
    let call = reporting_call();
    run(&mut state, &call);
    let beat = heartbeat(attempt(call.call_id, 1), Duration::from_micros(5_000));

    state
        .progress(&[numbered(beat.clone(), 1)], ts(60))
        .unwrap();
    state
        .progress(&[numbered(beat.clone(), 2)], ts(70))
        .unwrap();
    state.progress(&[numbered(beat, 1)], ts(80)).unwrap();

    assert_eq!(recorded(&state, call.call_id), Some(stamped_at(80)));
}
