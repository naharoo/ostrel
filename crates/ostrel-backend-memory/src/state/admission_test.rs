use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::types::{
    AttemptResult, CallState, DedupRecordState, DedupRef, ExpirySubject, Made, Next, QuotaCheck,
};

use crate::state::call_snapshot::CallSnapshotError;

use super::*;
use ostrel_gateway_proto::identifiers::CallId;
use crate::state::dedup::RecordKey;
use crate::state::test_support::{
    BEFORE_EXPIRY, DEDUP_KEY, DEDUP_SCOPE, DEDUP_WINDOW_MS, attempt, create, deadline_after, due, idempotent_call,
    new_call, quoted_call, rate_check, run, slots_check, ts,
};

#[test]
fn admitting_stores_the_call_with_its_dispatch_watchdog_and_call_deadline_entries() {
    let mut state = State::default();
    let call = new_call(&create(), ts(500));

    let admission = state.admit(call.clone(), ts(10)).unwrap();

    assert_eq!(
        admission,
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::New,
            admitted_at: ts(10),
            deadline: deadline_after(&call, ts(10)),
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
        due(&mut state, ExpiryKind::CallDeadline, ts(509)),
        Vec::new()
    );
    assert_eq!(
        due(&mut state, ExpiryKind::CallDeadline, ts(510)),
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
            made: Made::Replay,
            admitted_at: ts(10),
            deadline: deadline_after(&call, ts(10)),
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
    let call_id = CallId::generate();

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

fn record_of(state: &State, now: i64) -> Option<ostrel_backend::types::DedupRecord> {
    state.dedup.record(
        &RecordKey::named(&create(), DEDUP_SCOPE, DEDUP_KEY),
        ts(now),
        |held| state.calls.live(held, ts(now)).is_some(),
    )
}

fn attached(call: &NewCall, record_state: DedupRecordState, made: Made) -> Admission {
    Admission::Attached {
        call_id: call.call_id,
        record_state,
        made,
    }
}

#[test]
fn admitting_a_call_that_claims_a_key_makes_a_call_and_an_in_flight_record_it_names() {
    let mut state = State::default();
    let call = idempotent_call(&create(), ts(500), 1);

    let admission = state.admit(call.clone(), ts(10)).unwrap();

    assert_eq!(
        admission,
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::New,
            admitted_at: ts(10),
            deadline: deadline_after(&call, ts(10)),
        }
    );
    let record = record_of(&state, 11).unwrap();
    assert_eq!(
        (
            record.call_id,
            record.request_hash,
            record.state,
            record.admitted_at,
            record.expires_at
        ),
        (
            call.call_id,
            [1; 32],
            DedupRecordState::InFlight,
            ts(10),
            None
        )
    );
    let spec = call.dedup.unwrap();
    assert_eq!(
        state.calls.record(&call.call_id, ts(11)).unwrap().dedup,
        Some(DedupRef {
            scope_hash: spec.scope_hash,
            key_hash: spec.key_hash,
        })
    );
}

#[test]
fn an_equal_request_under_the_key_of_a_running_call_attaches_and_writes_no_call() {
    let mut state = State::default();
    let original = idempotent_call(&create(), ts(500), 1);
    state.admit(original.clone(), ts(10)).unwrap();
    let duplicate = idempotent_call(&create(), ts(600), 1);

    let admission = state.admit(duplicate.clone(), ts(20)).unwrap();

    assert_eq!(
        admission,
        attached(&original, DedupRecordState::InFlight, Made::New)
    );
    assert_eq!(state.calls.record(&duplicate.call_id, ts(21)), None);
    assert_eq!(
        due(&mut state, ExpiryKind::Dispatch, ts(1_000)),
        vec![ExpirySubject::Call(original.call_id)]
    );
    assert_eq!(
        due(&mut state, ExpiryKind::CallDeadline, ts(1_000)),
        vec![ExpirySubject::Call(original.call_id)]
    );
}

#[test]
fn another_request_under_the_key_of_a_running_call_conflicts_with_it_and_writes_no_call() {
    let mut state = State::default();
    let original = idempotent_call(&create(), ts(500), 1);
    state.admit(original.clone(), ts(10)).unwrap();
    let rival = idempotent_call(&create(), ts(600), 2);

    let admission = state.admit(rival.clone(), ts(20)).unwrap();

    assert_eq!(
        admission,
        Admission::Conflict {
            call_id: original.call_id,
            made: Made::New
        }
    );
    assert_eq!(state.calls.record(&rival.call_id, ts(21)), None);
    assert_eq!(record_of(&state, 21).unwrap().call_id, original.call_id);
}

#[test]
fn an_attach_and_a_conflict_sent_again_replay_their_answers() {
    let mut state = State::default();
    let original = idempotent_call(&create(), ts(500), 1);
    state.admit(original.clone(), ts(10)).unwrap();
    let duplicate = idempotent_call(&create(), ts(600), 1);
    let rival = idempotent_call(&create(), ts(600), 2);
    state.admit(duplicate.clone(), ts(20)).unwrap();
    state.admit(rival.clone(), ts(20)).unwrap();

    assert_eq!(
        state.admit(duplicate, ts(30)).unwrap(),
        attached(&original, DedupRecordState::InFlight, Made::Replay)
    );
    assert_eq!(
        state.admit(rival, ts(30)).unwrap(),
        Admission::Conflict {
            call_id: original.call_id,
            made: Made::Replay
        }
    );
}

#[test]
fn the_call_that_owns_the_key_sent_again_is_a_replay_that_keeps_its_record() {
    let mut state = State::default();
    let original = idempotent_call(&create(), ts(500), 1);
    state.admit(original.clone(), ts(10)).unwrap();

    let replay = state.admit(original.clone(), ts(20)).unwrap();

    assert_eq!(
        replay,
        Admission::Admitted {
            call_id: original.call_id,
            made: Made::Replay,
            admitted_at: ts(10),
            deadline: deadline_after(&original, ts(10)),
        }
    );
    assert_eq!(record_of(&state, 21).unwrap().admitted_at, ts(10));
}

#[test]
fn a_call_id_answered_for_one_request_and_sent_for_another_is_reused() {
    let mut state = State::default();
    state
        .admit(idempotent_call(&create(), ts(500), 1), ts(10))
        .unwrap();
    let duplicate = idempotent_call(&create(), ts(600), 1);
    state.admit(duplicate.clone(), ts(20)).unwrap();
    let changed = NewCall {
        dedup: idempotent_call(&create(), ts(600), 2).dedup,
        ..duplicate.clone()
    };

    let error = state.admit(changed, ts(30)).unwrap_err();

    assert_eq!(
        error,
        AdmitError::Call(AdmitCallError::Reused {
            call_id: duplicate.call_id
        })
    );
}

#[test]
fn a_key_whose_completed_record_expired_makes_a_new_call_with_a_new_record() {
    let mut state = State::default();
    let original = idempotent_call(&create(), ts(5_000_000), 1);
    run(&mut state, &original);
    state
        .complete(
            &attempt(original.call_id, 1),
            AttemptResult::Ok {
                result: Bytes::from_static(b"ok"),
            },
            &Next::Final,
            ts(200),
        )
        .unwrap();
    let window_ends = i64::try_from(DEDUP_WINDOW_MS).unwrap() * 1_000;
    let later = idempotent_call(&create(), ts(window_ends + 500), 1);

    assert_eq!(
        state.admit(later, ts(window_ends - 1)).unwrap(),
        attached(
            &original,
            DedupRecordState::Completed { cached: true },
            Made::New
        ),
        "the record is live until the end of its window"
    );
    let admission = state
        .admit(
            idempotent_call(&create(), ts(window_ends + 500), 1),
            ts(window_ends),
        )
        .unwrap();

    assert!(
        matches!(
            admission,
            Admission::Admitted {
                made: Made::New,
                ..
            }
        ),
        "{admission:?}"
    );
}

#[test]
fn a_dedup_window_that_ends_beyond_the_backend_time_range_is_rejected_and_admits_nothing() {
    let mut state = State::default();
    let mut call = idempotent_call(&create(), ts(500), 1);
    call.record
        .policy
        .as_mut()
        .unwrap()
        .idempotency
        .as_mut()
        .unwrap()
        .window_ms = u64::MAX / 4;

    let error = state.admit(call.clone(), ts(10)).unwrap_err();

    assert!(
        matches!(error, AdmitError::DedupWindow(TtlError::OutOfRange { .. })),
        "{error:?}"
    );
    assert_eq!(state.calls.record(&call.call_id, BEFORE_EXPIRY), None);
    assert_eq!(record_of(&state, 11), None);
    assert!(
        BackendError::from(error)
            .to_string()
            .contains("dedup window")
    );
}

#[test]
fn a_dedup_claim_its_record_does_not_back_is_rejected_and_makes_no_record() {
    let mut state = State::default();
    let mut call = idempotent_call(&create(), ts(500), 1);
    call.record.policy.as_mut().unwrap().idempotency = None;

    let error = state.admit(call.clone(), ts(10)).unwrap_err();

    assert_eq!(
        error,
        AdmitError::Call(AdmitCallError::Snapshot(
            CallSnapshotError::DedupWithoutPolicy {
                call_id: call.call_id
            }
        ))
    );
    assert_eq!(record_of(&state, 11), None);
}

#[test]
fn a_rejected_attach_is_rejected_again_when_sent_again() {
    let mut state = State::default();
    state
        .admit(idempotent_call(&create(), ts(500), 1), ts(10))
        .unwrap();
    let mut invalid = idempotent_call(&create(), ts(600), 1);
    invalid.record.idempotency_key.clear();
    let rejection = AdmitError::Call(AdmitCallError::Snapshot(
        CallSnapshotError::DedupWithoutKey {
            call_id: invalid.call_id,
        },
    ));

    assert_eq!(state.admit(invalid.clone(), ts(20)), Err(rejection.clone()));
    assert_eq!(state.admit(invalid, ts(21)), Err(rejection));
}

fn throttled(quota: &str, retry_after: Duration) -> Admission {
    Admission::Throttled {
        quota: quota.to_owned(),
        retry_after,
    }
}

fn admitted(call: &NewCall) -> Admission {
    Admission::Admitted {
        call_id: call.call_id,
        made: Made::New,
        admitted_at: ts(0),
        deadline: deadline_after(call, ts(0)),
    }
}

#[test]
fn an_admit_over_its_rate_is_throttled_and_writes_nothing() {
    let mut state = State::default();
    let quotas = || vec![rate_check("tenant-rate", "acme", 1.0, 1)];
    state
        .admit(quoted_call(&create(), ts(500), quotas()), ts(0))
        .unwrap();
    let refused = quoted_call(&create(), ts(500), quotas());

    let answer = state.admit(refused.clone(), ts(0)).unwrap();

    assert_eq!(answer, throttled("tenant-rate", Duration::from_secs(1)));
    assert_eq!(state.calls.record(&refused.call_id, BEFORE_EXPIRY), None);
    assert_eq!(
        due(&mut state, ExpiryKind::CallDeadline, ts(500)).len(),
        1,
        "only the admitted call has a deadline entry"
    );
}

#[test]
fn an_admit_at_the_limit_of_its_concurrency_is_throttled_with_no_time_to_wait() {
    let mut state = State::default();
    let quotas = || vec![slots_check("tenant-calls", "acme", 1)];
    state
        .admit(quoted_call(&create(), ts(500), quotas()), ts(0))
        .unwrap();
    let refused = quoted_call(&create(), ts(500), quotas());

    assert_eq!(
        state.admit(refused.clone(), ts(0)).unwrap(),
        throttled("tenant-calls", Duration::ZERO)
    );
    assert_eq!(state.calls.record(&refused.call_id, BEFORE_EXPIRY), None);
}

#[test]
fn the_slot_of_a_call_whose_deadline_completed_it_is_free_again() {
    let mut state = State::default();
    let quotas = || vec![slots_check("tenant-calls", "acme", 1)];
    let first = quoted_call(&create(), ts(500), quotas());
    state.admit(first.clone(), ts(0)).unwrap();
    state.calls.complete_at_deadline(&first.call_id, ts(500));
    let next = quoted_call(&create(), ts(900), quotas());

    assert_eq!(
        state.admit(next.clone(), ts(600)).unwrap(),
        Admission::Admitted {
            call_id: next.call_id,
            made: Made::New,
            admitted_at: ts(600),
            deadline: deadline_after(&next, ts(600)),
        }
    );
}

#[test]
fn a_refusal_by_the_concurrency_quota_leaves_the_rate_quota_unconsumed() {
    let mut state = State::default();
    state
        .admit(
            quoted_call(
                &create(),
                ts(500),
                vec![slots_check("tenant-calls", "acme", 1)],
            ),
            ts(0),
        )
        .unwrap();
    let both = vec![
        rate_check("tenant-rate", "acme", 1.0, 1),
        slots_check("tenant-calls", "acme", 1),
    ];

    assert_eq!(
        state
            .admit(quoted_call(&create(), ts(500), both), ts(0))
            .unwrap(),
        throttled("tenant-calls", Duration::ZERO)
    );

    let only_rate = quoted_call(
        &create(),
        ts(500),
        vec![rate_check("tenant-rate", "acme", 1.0, 1)],
    );
    assert_eq!(
        state.admit(only_rate.clone(), ts(0)).unwrap(),
        admitted(&only_rate)
    );
}

#[test]
fn a_replayed_admission_consumes_no_quota_again() {
    let mut state = State::default();
    let call = quoted_call(
        &create(),
        ts(500),
        vec![
            rate_check("tenant-rate", "acme", 1.0, 2),
            slots_check("tenant-calls", "acme", 2),
        ],
    );
    state.admit(call.clone(), ts(0)).unwrap();

    assert_eq!(
        state.admit(call.clone(), ts(0)).unwrap(),
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::Replay,
            admitted_at: ts(0),
            deadline: deadline_after(&call, ts(0)),
        }
    );

    let next = quoted_call(&create(), ts(500), call.quotas);
    assert_eq!(
        state.admit(next.clone(), ts(0)).unwrap(),
        admitted(&next),
        "one rate and one slot are left"
    );
}

fn idempotent_quoted(request: u8, quotas: Vec<QuotaCheck>) -> NewCall {
    NewCall {
        quotas,
        ..idempotent_call(&create(), ts(500), request)
    }
}

#[test]
fn an_attach_and_a_conflict_consume_rate_and_no_slot() {
    let mut state = State::default();
    let quotas = || {
        vec![
            rate_check("tenant-rate", "acme", 1.0, 3),
            slots_check("tenant-calls", "acme", 1),
        ]
    };
    state.admit(idempotent_quoted(1, quotas()), ts(0)).unwrap();

    let duplicate = state.admit(idempotent_quoted(1, quotas()), ts(0)).unwrap();
    let rival = state.admit(idempotent_quoted(2, quotas()), ts(0)).unwrap();

    assert!(
        matches!(duplicate, Admission::Attached { .. }),
        "{duplicate:?}"
    );
    assert!(matches!(rival, Admission::Conflict { .. }), "{rival:?}");
    assert_eq!(
        state.admit(idempotent_quoted(1, quotas()), ts(0)).unwrap(),
        throttled("tenant-rate", Duration::from_secs(1)),
        "the three of the burst are spent"
    );
}

#[test]
fn a_replayed_attach_consumes_no_rate_again() {
    let mut state = State::default();
    let quotas = || vec![rate_check("tenant-rate", "acme", 1.0, 3)];
    state.admit(idempotent_quoted(1, quotas()), ts(0)).unwrap();
    let duplicate = idempotent_quoted(1, quotas());
    state.admit(duplicate.clone(), ts(0)).unwrap();

    let replay = state.admit(duplicate, ts(0)).unwrap();

    assert!(
        matches!(
            replay,
            Admission::Attached {
                made: Made::Replay,
                ..
            }
        ),
        "{replay:?}"
    );
    let another = quoted_call(&create(), ts(500), quotas());
    assert_eq!(
        state.admit(another.clone(), ts(0)).unwrap(),
        admitted(&another),
        "the call and its one attach consumed two of the burst of three"
    );
}

#[test]
fn a_quota_that_cannot_be_enforced_is_rejected_and_consumes_nothing() {
    let mut state = State::default();
    let bad = quoted_call(
        &create(),
        ts(500),
        vec![
            rate_check("tenant-rate", "acme", 1.0, 1),
            slots_check("tenant-calls", "acme", 0),
        ],
    );

    let error = state.admit(bad, ts(0)).unwrap_err();

    assert!(matches!(
        BackendError::from(error),
        BackendError::Invalid { .. }
    ));
    let good = quoted_call(
        &create(),
        ts(500),
        vec![rate_check("tenant-rate", "acme", 1.0, 1)],
    );
    assert_eq!(state.admit(good.clone(), ts(0)).unwrap(), admitted(&good));
}
