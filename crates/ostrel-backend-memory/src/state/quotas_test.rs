use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::types::Admission;
use ostrel_gateway_proto::identifiers::CallId;

use super::*;
use crate::state::test_support::{rate_check, slots_check, terms, ts};

const SECOND: i64 = 1_000_000;

fn rate(burst: u32) -> QuotaTerms {
    terms(&rate_check("tenant-rate", "acme", 1.0, burst))
}

fn slots(max: u32) -> QuotaTerms {
    terms(&slots_check("tenant-calls", "acme", max))
}

fn batch(size: u32) -> NonZeroU32 {
    NonZeroU32::new(size).unwrap()
}

fn passes(state: &mut QuotasState, quotas: &[QuotaTerms], at: i64) -> bool {
    match state.check_rates(quotas, ts(at)) {
        Ok(taken) => {
            state.consume_rates(taken);
            true
        }
        Err(_) => false,
    }
}

fn throttle(quota: &str, retry_after: Duration) -> Throttle {
    Throttle {
        quota: quota.to_owned(),
        retry_after,
    }
}

fn live(calls: &[CallId]) -> impl Fn(&CallId) -> bool + use<> {
    let calls: BTreeSet<CallId> = calls.iter().copied().collect();
    move |call_id| calls.contains(call_id)
}

#[test]
fn checking_a_rate_consumes_nothing_until_it_is_taken() {
    let mut state = QuotasState::default();

    for _ in 0..3 {
        assert!(state.check_rates(&[rate(1)], ts(0)).is_ok());
    }

    assert!(passes(&mut state, &[rate(1)], 0), "the burst is whole");
}

#[test]
fn a_taken_rate_throttles_the_next_check_by_the_time_left_to_wait() {
    let mut state = QuotasState::default();
    assert!(passes(&mut state, &[rate(1)], 0));

    assert_eq!(
        state.check_rates(&[rate(1)], ts(0)).unwrap_err(),
        throttle("tenant-rate", Duration::from_secs(1))
    );
    assert_eq!(
        state.check_rates(&[rate(1)], ts(SECOND - 1)).unwrap_err(),
        throttle("tenant-rate", Duration::from_micros(1))
    );
    assert!(state.check_rates(&[rate(1)], ts(SECOND)).is_ok());
}

#[test]
fn the_first_quota_that_refuses_names_itself_and_none_of_them_is_consumed() {
    let mut state = QuotasState::default();
    let spent = terms(&rate_check("spent", "acme", 1.0, 1));
    assert!(passes(&mut state, std::slice::from_ref(&spent), 0));

    assert_eq!(
        state
            .check_rates(&[rate(2), spent.clone()], ts(0))
            .unwrap_err(),
        throttle("spent", Duration::from_secs(1))
    );

    assert!(passes(&mut state, &[rate(2)], 0));
    assert!(passes(&mut state, &[rate(2)], 0));
    assert!(!passes(&mut state, &[rate(2)], 0), "the burst was two");
}

#[test]
fn rates_of_other_keys_are_separate() {
    let mut state = QuotasState::default();
    assert!(passes(&mut state, &[rate(1)], 0));

    let other = terms(&rate_check("tenant-rate", "globex", 1.0, 1));

    assert!(passes(&mut state, &[other], 0));
}

#[test]
fn a_throttle_becomes_the_admission_that_names_it() {
    assert_eq!(
        Admission::from(throttle("tenant-rate", Duration::from_secs(2))),
        Admission::Throttled {
            quota: "tenant-rate".to_owned(),
            retry_after: Duration::from_secs(2)
        }
    );
}

#[test]
fn a_concurrency_key_at_its_limit_throttles_with_no_time_to_wait() {
    let mut state = QuotasState::default();
    let holder = CallId::generate();
    state.take_slots(&[slots(1)], holder);

    assert_eq!(
        state.check_slots(&[slots(1)], live(&[holder])),
        Err(throttle("tenant-calls", Duration::ZERO))
    );
}

#[test]
fn a_key_below_its_limit_has_a_slot_for_one_more() {
    let mut state = QuotasState::default();
    let holder = CallId::generate();
    state.take_slots(&[slots(2)], holder);

    assert_eq!(state.check_slots(&[slots(2)], live(&[holder])), Ok(()));
}

#[test]
fn the_slot_of_a_call_that_is_not_live_is_pruned_at_the_limit() {
    let mut state = QuotasState::default();
    let finished = CallId::generate();
    state.take_slots(&[slots(1)], finished);

    assert_eq!(state.check_slots(&[slots(1)], live(&[])), Ok(()));

    let next = CallId::generate();
    state.take_slots(&[slots(1)], next);
    assert_eq!(
        state.check_slots(&[slots(1)], live(&[next])),
        Err(throttle("tenant-calls", Duration::ZERO)),
        "only the live call holds a slot"
    );
}

#[test]
fn taking_slots_leaves_rate_quotas_alone_and_takes_one_slot_of_each_concurrency_quota() {
    let mut state = QuotasState::default();
    let call = CallId::generate();
    let other_slots = terms(&slots_check("user-calls", "alice", 1));

    state.take_slots(&[rate(1), slots(1), other_slots.clone()], call);

    assert_eq!(
        state.check_slots(&[slots(1)], live(&[call])),
        Err(throttle("tenant-calls", Duration::ZERO))
    );
    assert_eq!(
        state.check_slots(&[other_slots], live(&[call])),
        Err(throttle("user-calls", Duration::ZERO))
    );
    assert!(passes(&mut state, &[rate(1)], 0), "no rate was consumed");
}

#[test]
fn a_call_holds_a_slot_once_however_often_it_is_taken() {
    let mut state = QuotasState::default();
    let call = CallId::generate();
    state.take_slots(&[slots(2)], call);
    state.take_slots(&[slots(2)], call);

    assert_eq!(state.check_slots(&[slots(2)], live(&[call])), Ok(()));
}

#[test]
fn a_refused_check_takes_no_slot_of_the_keys_it_looked_at() {
    let mut state = QuotasState::default();
    let holder = CallId::generate();
    let user = terms(&slots_check("user-calls", "alice", 1));
    state.take_slots(&[slots(1)], holder);

    assert_eq!(
        state.check_slots(&[user.clone(), slots(1)], live(&[holder])),
        Err(throttle("tenant-calls", Duration::ZERO))
    );

    assert_eq!(state.check_slots(&[user], live(&[holder])), Ok(()));
}

#[test]
fn a_sweep_deletes_the_rate_states_that_cannot_throttle_any_more() {
    let mut state = QuotasState::default();
    assert!(passes(&mut state, &[rate(1)], 0));

    assert_eq!(state.sweep(ts(SECOND - 1), batch(10), live(&[])), 0);
    assert_eq!(state.sweep(ts(SECOND), batch(10), live(&[])), 1);
    assert_eq!(state.sweep(ts(SECOND), batch(10), live(&[])), 0);
    assert!(passes(&mut state, &[rate(1)], SECOND));
}

#[test]
fn a_sweep_prunes_the_slots_of_calls_that_are_not_live_and_drops_a_key_left_empty() {
    let mut state = QuotasState::default();
    let finished = CallId::generate();
    let running = CallId::generate();
    state.take_slots(&[slots(5)], finished);
    state.take_slots(&[slots(5)], running);

    assert_eq!(state.sweep(ts(0), batch(10), live(&[running])), 1);
    assert_eq!(state.sweep(ts(0), batch(10), live(&[running])), 0);
    assert_eq!(state.sweep(ts(0), batch(10), live(&[])), 1);
    assert_eq!(state.sweep(ts(0), batch(10), live(&[])), 0);
}

#[test]
fn a_sweep_deletes_no_more_than_its_batch() {
    let mut state = QuotasState::default();
    for key in ["a", "b", "c"] {
        let quota = terms(&rate_check("tenant-rate", key, 1.0, 1));
        assert!(passes(&mut state, &[quota], 0));
    }

    assert_eq!(state.sweep(ts(SECOND), batch(2), live(&[])), 2);
    assert_eq!(state.sweep(ts(SECOND), batch(2), live(&[])), 1);
}
