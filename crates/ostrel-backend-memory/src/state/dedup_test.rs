use std::num::NonZeroU32;

use bytes::Bytes;
use ostrel_backend::types::{DedupRecordState, ForwardedToken, Made};
use ostrel_gateway_proto::identifiers::CallId;

use super::*;
use crate::state::test_support::{
    DEDUP_KEY, DEDUP_SCOPE, create, deadline_after, idempotent_call, op, ts,
};

/// Every call lives.
fn alive(_call_id: &CallId) -> bool {
    true
}

fn batch(size: u32) -> NonZeroU32 {
    NonZeroU32::new(size).unwrap()
}

fn key() -> RecordKey {
    RecordKey::named(&create(), DEDUP_SCOPE, DEDUP_KEY)
}

fn claimed(state: &mut DedupState, request: u8) -> CallId {
    let call_id = CallId::generate();
    state.claim(key(), call_id, [request; 32], ts(10));
    call_id
}

fn settlement(call_id: CallId, effect: RecordEffect, expires_at: i64) -> Settlement {
    Settlement {
        key: key(),
        call_id,
        effect,
        expires_at: ts(expires_at),
    }
}

fn attached(call_id: CallId) -> Admission {
    Admission::Attached {
        call_id,
        record_state: DedupRecordState::InFlight,
        made: Made::New,
    }
}

#[test]
fn a_record_is_named_by_its_op_its_scope_and_its_key() {
    let spec = idempotent_call(&create(), ts(500), 1).dedup.unwrap();

    assert_eq!(
        RecordKey::of(&create(), &spec),
        RecordKey::named(&create(), DEDUP_SCOPE, DEDUP_KEY)
    );
    assert_ne!(
        RecordKey::named(&create(), DEDUP_SCOPE, DEDUP_KEY),
        RecordKey::named(&op("acme.orders.v1.Orders/Ship"), DEDUP_SCOPE, DEDUP_KEY)
    );
    assert_ne!(
        RecordKey::named(&create(), DEDUP_SCOPE, DEDUP_KEY),
        RecordKey::named(&create(), "tenant:other", DEDUP_KEY)
    );
    assert_ne!(
        RecordKey::named(&create(), DEDUP_SCOPE, DEDUP_KEY),
        RecordKey::named(&create(), DEDUP_SCOPE, "order-18")
    );
}

#[test]
fn a_key_nobody_claimed_has_no_record() {
    let state = DedupState::default();

    assert_eq!(state.record(&key(), ts(0), alive), None);
}

#[test]
fn a_claimed_key_has_an_in_flight_record_that_never_expires_by_time() {
    let mut state = DedupState::default();
    let call_id = claimed(&mut state, 1);

    let expected = Some(DedupRecord {
        call_id,
        request_hash: [1; 32],
        state: DedupRecordState::InFlight,
        admitted_at: ts(10),
        expires_at: None,
    });
    assert_eq!(state.record(&key(), ts(10), alive), expected);
    assert_eq!(state.record(&key(), ts(i64::MAX / 2), alive), expected);
}

#[test]
fn a_completed_record_is_live_until_its_expiry_and_absent_from_it_on() {
    let mut state = DedupState::default();
    let call_id = claimed(&mut state, 1);

    state.settle(&settlement(
        call_id,
        RecordEffect::Complete { cached: true },
        500,
    ));

    let completed = Some(DedupRecord {
        call_id,
        request_hash: [1; 32],
        state: DedupRecordState::Completed { cached: true },
        admitted_at: ts(10),
        expires_at: Some(ts(500)),
    });
    assert_eq!(state.record(&key(), ts(499), alive), completed);
    assert_eq!(state.record(&key(), ts(500), alive), None);
    assert_eq!(state.record(&key(), ts(501), alive), None);
}

#[test]
fn a_completed_record_remembers_that_its_result_was_not_cached() {
    let mut state = DedupState::default();
    let call_id = claimed(&mut state, 1);

    state.settle(&settlement(
        call_id,
        RecordEffect::Complete { cached: false },
        500,
    ));

    assert_eq!(
        state
            .record(&key(), ts(20), alive)
            .map(|record| record.state),
        Some(DedupRecordState::Completed { cached: false })
    );
}

#[test]
fn releasing_a_record_deletes_it_so_the_key_is_free() {
    let mut state = DedupState::default();
    let call_id = claimed(&mut state, 1);

    state.settle(&settlement(call_id, RecordEffect::Release, 500));

    assert_eq!(state.record(&key(), ts(20), alive), None);
}

#[test]
fn a_settlement_of_a_call_that_does_not_own_the_record_changes_nothing() {
    let mut state = DedupState::default();
    let owner = claimed(&mut state, 1);

    state.settle(&settlement(CallId::generate(), RecordEffect::Release, 500));
    state.settle(&settlement(
        CallId::generate(),
        RecordEffect::Complete { cached: true },
        500,
    ));

    assert_eq!(
        state
            .record(&key(), ts(20), alive)
            .map(|record| (record.call_id, record.state)),
        Some((owner, DedupRecordState::InFlight))
    );
}

#[test]
fn a_settlement_of_a_record_that_is_no_longer_in_flight_changes_nothing() {
    let mut state = DedupState::default();
    let call_id = claimed(&mut state, 1);
    state.settle(&settlement(
        call_id,
        RecordEffect::Complete { cached: true },
        500,
    ));

    state.settle(&settlement(call_id, RecordEffect::Release, 900));
    state.settle(&settlement(
        call_id,
        RecordEffect::Complete { cached: false },
        900,
    ));

    assert_eq!(
        state
            .record(&key(), ts(20), alive)
            .map(|record| (record.state, record.expires_at)),
        Some((DedupRecordState::Completed { cached: true }, Some(ts(500))))
    );
}

#[test]
fn a_settlement_of_an_unknown_key_changes_nothing() {
    let mut state = DedupState::default();

    state.settle(&settlement(CallId::generate(), RecordEffect::Release, 500));

    assert_eq!(state.record(&key(), ts(20), alive), None);
}

#[test]
fn claiming_a_key_whose_record_expired_replaces_it() {
    let mut state = DedupState::default();
    let first = claimed(&mut state, 1);
    state.settle(&settlement(
        first,
        RecordEffect::Complete { cached: true },
        500,
    ));
    let second = CallId::generate();

    state.claim(key(), second, [2; 32], ts(500));

    assert_eq!(
        state.record(&key(), ts(500), alive).map(|record| (
            record.call_id,
            record.request_hash,
            record.admitted_at
        )),
        Some((second, [2; 32], ts(500)))
    );
}

#[test]
fn an_answer_sent_again_is_replayed_as_it_was_given() {
    let mut state = DedupState::default();
    let call = idempotent_call(&create(), ts(500), 1);
    let original = CallId::generate();
    let answer = attached(original);
    state.remember(&call, &answer, deadline_after(&call, ts(0)));

    let replay = state.answer(&call, ts(100)).unwrap();

    assert_eq!(
        replay,
        Some(Admission::Attached {
            call_id: original,
            record_state: DedupRecordState::InFlight,
            made: Made::Replay,
        })
    );
}

#[test]
fn an_answer_keeps_no_forwarded_token_of_a_call_that_was_never_stored() {
    let mut state = DedupState::default();
    let call = NewCall {
        forwarded_token: Some(ForwardedToken::new(Bytes::from_static(b"the user token"))),
        ..idempotent_call(&create(), ts(500), 1)
    };
    state.remember(
        &call,
        &attached(CallId::generate()),
        deadline_after(&call, ts(0)),
    );

    let kept = &state.answers[&call.call_id].call;

    assert_eq!(kept.forwarded_token, None);
    assert!(
        kept.is_the_same_call_as(&call),
        "the same call sent again is still the same call"
    );
}

#[test]
fn a_conflict_sent_again_is_replayed_as_a_conflict() {
    let mut state = DedupState::default();
    let call = idempotent_call(&create(), ts(500), 1);
    let original = CallId::generate();
    state.remember(
        &call,
        &Admission::Conflict {
            call_id: original,
            made: Made::New,
        },
        deadline_after(&call, ts(0)),
    );

    assert_eq!(
        state.answer(&call, ts(100)).unwrap(),
        Some(Admission::Conflict {
            call_id: original,
            made: Made::Replay,
        })
    );
}

#[test]
fn a_call_id_nobody_answered_has_no_answer() {
    let state = DedupState::default();

    assert_eq!(
        state.answer(&idempotent_call(&create(), ts(500), 1), ts(0)),
        Ok(None)
    );
}

#[test]
fn a_call_id_answered_for_another_request_is_reused() {
    let mut state = DedupState::default();
    let call = idempotent_call(&create(), ts(500), 1);
    state.remember(
        &call,
        &attached(CallId::generate()),
        deadline_after(&call, ts(0)),
    );
    let other = NewCall {
        dedup: idempotent_call(&create(), ts(500), 2).dedup,
        ..call.clone()
    };

    assert_eq!(
        state.answer(&other, ts(100)),
        Err(AdmitCallError::Reused {
            call_id: call.call_id
        })
    );
}

#[test]
fn an_answer_is_kept_until_the_deadline_of_the_call_it_answered() {
    let mut state = DedupState::default();
    let call = idempotent_call(&create(), ts(500), 1);
    state.remember(
        &call,
        &attached(CallId::generate()),
        deadline_after(&call, ts(0)),
    );

    assert!(state.answer(&call, ts(499)).unwrap().is_some());
    assert_eq!(state.answer(&call, ts(500)), Ok(None));
}

#[test]
fn sweeping_deletes_expired_completed_records_and_expired_answers_up_to_the_batch() {
    let mut state = DedupState::default();
    let call_id = claimed(&mut state, 1);
    state.settle(&settlement(
        call_id,
        RecordEffect::Complete { cached: true },
        500,
    ));
    let call = idempotent_call(&create(), ts(400), 1);
    state.remember(&call, &attached(call_id), deadline_after(&call, ts(0)));

    assert_eq!(
        state.sweep(ts(399), batch(10), alive),
        0,
        "nothing has expired"
    );
    assert_eq!(
        state.sweep(ts(500), batch(1), alive),
        1,
        "a sweep stops at its batch"
    );
    assert_eq!(
        state.sweep(ts(500), batch(10), alive),
        1,
        "and the next takes the rest"
    );
    assert_eq!(
        state.sweep(ts(500), batch(10), alive),
        0,
        "there is nothing more"
    );
}

#[test]
fn sweeping_never_deletes_an_in_flight_record() {
    let mut state = DedupState::default();
    claimed(&mut state, 1);

    assert_eq!(state.sweep(ts(i64::MAX / 2), batch(10), alive), 0);
    assert!(state.record(&key(), ts(i64::MAX / 2), alive).is_some());
}

fn only(call_id: CallId) -> impl Fn(&CallId) -> bool {
    move |asked| *asked == call_id
}

#[test]
fn an_in_flight_record_of_a_call_that_is_gone_reads_as_absent_and_a_completed_one_does_not() {
    let mut state = DedupState::default();
    let owner = claimed(&mut state, 1);

    assert_eq!(
        state
            .record(&key(), ts(20), only(owner))
            .map(|record| record.call_id),
        Some(owner),
        "its call lives"
    );
    assert_eq!(
        state.record(&key(), ts(20), only(CallId::generate())),
        None,
        "its call is gone"
    );

    state.settle(&settlement(
        owner,
        RecordEffect::Complete { cached: true },
        500,
    ));

    assert_eq!(
        state
            .record(&key(), ts(20), only(CallId::generate()))
            .map(|record| record.state),
        Some(DedupRecordState::Completed { cached: true }),
        "a completed record outlives the record of its call"
    );
}

#[test]
fn a_sweep_deletes_the_in_flight_records_of_calls_that_are_gone_up_to_its_batch_and_no_other() {
    let mut state = DedupState::default();
    let lives = CallId::generate();
    let kept = RecordKey::named(&create(), DEDUP_SCOPE, "kept");
    state.claim(kept.clone(), lives, [1; 32], ts(10));
    for number in 0..3 {
        state.claim(
            RecordKey::named(&create(), DEDUP_SCOPE, &format!("gone-{number}")),
            CallId::generate(),
            [2; 32],
            ts(10),
        );
    }

    assert_eq!(state.sweep(ts(20), batch(2), only(lives)), 2);
    assert_eq!(state.sweep(ts(20), batch(2), only(lives)), 1);
    assert_eq!(state.sweep(ts(20), batch(2), only(lives)), 0);
    assert_eq!(
        state
            .record(&kept, ts(20), only(lives))
            .map(|record| record.call_id),
        Some(lives),
        "the record of the call that lives stays"
    );
}

#[test]
fn a_sweep_deletes_no_completed_record_for_the_loss_of_its_call() {
    let mut state = DedupState::default();
    let owner = claimed(&mut state, 1);
    state.settle(&settlement(
        owner,
        RecordEffect::Complete { cached: true },
        500,
    ));

    assert_eq!(state.sweep(ts(20), batch(10), only(CallId::generate())), 0);
}
