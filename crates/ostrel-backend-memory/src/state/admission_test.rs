use std::time::Duration;

use ostrel_backend::types::{CallState, ExpirySubject, Made};

use crate::state::call_snapshot::CallSnapshotError;

use super::*;
use crate::state::test_support::{BEFORE_EXPIRY, create, due, new_call, ts};

#[test]
fn admitting_stores_the_call_with_its_dispatch_watchdog_and_call_deadline_entries() {
    let mut state = State::default();
    let call = new_call(&create(), ts(500));

    let admission = state.admit(call.clone(), ts(10)).unwrap();

    assert_eq!(
        admission,
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::New
        }
    );
    assert_eq!(
        state
            .calls
            .record(&call.call_id, BEFORE_EXPIRY)
            .map(|record| record.state),
        Some(CallState::Admitted)
    );
    assert_eq!(due(&mut state, ExpiryKind::Dispatch, ts(59)), Vec::new());
    assert_eq!(
        due(&mut state, ExpiryKind::Dispatch, ts(60)),
        vec![ExpirySubject::Call(call.call_id)]
    );
    assert_eq!(
        due(&mut state, ExpiryKind::CallDeadline, ts(499)),
        Vec::new()
    );
    assert_eq!(
        due(&mut state, ExpiryKind::CallDeadline, ts(500)),
        vec![ExpirySubject::Call(call.call_id)]
    );
}

#[test]
fn a_replayed_admission_schedules_nothing_again() {
    let mut state = State::default();
    let call = new_call(&create(), ts(500));
    state.admit(call.clone(), ts(10)).unwrap();
    state
        .expiry
        .remove(&call_entry(ExpiryKind::Dispatch, call.call_id));

    let replay = state.admit(call.clone(), ts(20)).unwrap();

    assert_eq!(
        replay,
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::Replay
        }
    );
    assert_eq!(
        due(&mut state, ExpiryKind::Dispatch, ts(1_000)),
        Vec::new(),
        "the replay created no second Dispatch watchdog"
    );
}

#[test]
fn an_unrepresentable_dispatch_grace_is_rejected_and_admits_nothing() {
    let mut state = State::default();
    let call = NewCall {
        dispatch_grace: Duration::ZERO,
        ..new_call(&create(), ts(500))
    };

    let error = state.admit(call.clone(), ts(10)).unwrap_err();

    assert_eq!(error, AdmitError::DispatchGrace(TtlError::Zero));
    assert_eq!(
        error.to_string(),
        "the dispatch grace is unusable: a ttl must be longer than zero"
    );
    assert_eq!(state.calls.record(&call.call_id, BEFORE_EXPIRY), None);
    assert_eq!(
        due(&mut state, ExpiryKind::CallDeadline, ts(500)),
        Vec::new()
    );
}

#[test]
fn a_rejected_call_schedules_nothing() {
    let mut state = State::default();
    let mut call = new_call(&create(), ts(500));
    call.record.revision = 0;

    let error = state.admit(call.clone(), ts(10)).unwrap_err();

    assert_eq!(
        error,
        AdmitError::Call(AdmitCallError::Snapshot(CallSnapshotError::RevisionZero {
            call_id: call.call_id
        }))
    );
    assert_eq!(due(&mut state, ExpiryKind::Dispatch, ts(1_000)), Vec::new());
    assert_eq!(
        due(&mut state, ExpiryKind::CallDeadline, ts(1_000)),
        Vec::new()
    );
}

#[test]
fn admission_errors_keep_the_backend_error_of_their_cause() {
    let call_id = ostrel_proto::identifiers::CallId::generate();

    let grace = BackendError::from(AdmitError::DispatchGrace(TtlError::Zero));
    let reused = BackendError::from(AdmitError::Call(AdmitCallError::Reused { call_id }));

    assert!(
        matches!(&grace, BackendError::Invalid { detail } if detail == "the dispatch grace is unusable: a ttl must be longer than zero"),
        "{grace:?}"
    );
    assert!(
        matches!(&reused, BackendError::Conflict { detail } if *detail == format!("call {call_id} is already admitted as another call")),
        "{reused:?}"
    );
}
