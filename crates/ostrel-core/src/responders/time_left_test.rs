use std::time::Duration;

use ostrel_gateway_proto::identifiers::Ts;

use super::time_left;

const NOW: i64 = 1_800_000_000_000_000;

fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).expect("the test instant is valid")
}

#[test]
fn an_attempt_with_no_timeout_of_its_own_has_what_is_left_of_the_calls_deadline() {
    assert_eq!(
        time_left(ts(NOW + 30_000_000), None, ts(NOW)),
        Duration::from_secs(30)
    );
}

#[test]
fn an_attempt_whose_own_deadline_comes_first_has_what_is_left_of_that() {
    assert_eq!(
        time_left(ts(NOW + 30_000_000), Some(ts(NOW + 5_000_000)), ts(NOW)),
        Duration::from_secs(5)
    );
}

#[test]
fn an_attempt_whose_own_deadline_comes_after_the_calls_has_what_is_left_of_the_calls() {
    assert_eq!(
        time_left(ts(NOW + 5_000_000), Some(ts(NOW + 30_000_000)), ts(NOW)),
        Duration::from_secs(5)
    );
}

#[test]
fn what_is_left_is_counted_to_the_microsecond() {
    assert_eq!(
        time_left(ts(NOW + 1), None, ts(NOW)),
        Duration::from_micros(1)
    );
    assert_eq!(
        time_left(ts(NOW + 1_500_001), None, ts(NOW)),
        Duration::new(1, 500_001_000)
    );
}

#[test]
fn an_attempt_at_its_deadline_has_nothing_left() {
    assert_eq!(time_left(ts(NOW), None, ts(NOW)), Duration::ZERO);
    assert_eq!(
        time_left(ts(NOW + 9_000_000), Some(ts(NOW)), ts(NOW)),
        Duration::ZERO
    );
}

#[test]
fn an_attempt_past_its_deadline_has_nothing_left_not_a_negative_time() {
    assert_eq!(time_left(ts(NOW - 1), None, ts(NOW)), Duration::ZERO);
    assert_eq!(
        time_left(ts(NOW + 9_000_000), Some(ts(NOW - 7_000_000)), ts(NOW)),
        Duration::ZERO
    );
}

#[test]
fn an_attempt_one_microsecond_before_its_deadline_still_has_that_microsecond() {
    assert_eq!(
        time_left(ts(NOW), Some(ts(NOW - 1)), ts(NOW - 2)),
        Duration::from_micros(1)
    );
}
