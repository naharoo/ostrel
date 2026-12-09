use std::time::Duration;

use super::*;

fn at(seconds: i64) -> Ts {
    Ts::try_from(seconds * 1_000_000).unwrap()
}

#[test]
fn a_joiner_with_less_time_than_the_call_keeps_its_own_deadline() {
    assert_eq!(values(at(100)).deadline_of_joiner(at(60)), at(60));
}

#[test]
fn a_joiner_with_more_time_than_the_call_ends_with_the_call() {
    assert_eq!(values(at(100)).deadline_of_joiner(at(160)), at(100));
}

#[test]
fn a_joiner_whose_time_ends_with_the_call_keeps_that_deadline() {
    assert_eq!(values(at(100)).deadline_of_joiner(at(100)), at(100));
}

#[test]
fn a_joiner_one_microsecond_before_the_call_ends_keeps_its_own_deadline() {
    let call = at(100);
    let own = Ts::try_from(call.unix_micros() - 1).unwrap();

    assert_eq!(values(call).deadline_of_joiner(own), own);
}

#[test]
fn a_joiner_one_microsecond_after_the_call_ends_with_the_call() {
    let call = at(100);
    let own = Ts::try_from(call.unix_micros() + 1).unwrap();

    assert_eq!(values(call).deadline_of_joiner(own), call);
}

fn values(call_deadline: Ts) -> JoinedValues {
    JoinedValues {
        revision: 1,
        effective_timeout: Duration::from_secs(10),
        effective_wait_for_responder: Duration::ZERO,
        effective_max_attempts: 1,
        effective_attempt_timeout: None,
        call_deadline,
    }
}
