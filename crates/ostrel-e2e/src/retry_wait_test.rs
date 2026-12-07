use super::*;

const WHOLE: Duration = Duration::from_secs(1000);
const RAN: Duration = Duration::from_secs(7);
const SKEW: Duration = Duration::from_millis(300);
/// The whole less the time that ran, which is the least a wait may be.
const LEAST: Duration = Duration::from_secs(993);

fn read(retry_after: Option<Duration>, skew: Duration) -> Wait {
    Wait::of(retry_after, WHOLE, RAN, skew)
}

#[test]
fn no_retry_after_is_none() {
    assert_eq!(read(None, SKEW), Wait::None);
}

#[test]
fn a_retry_after_of_zero_is_zero() {
    assert_eq!(read(Some(Duration::ZERO), SKEW), Wait::Zero);
}

#[test]
fn a_wait_short_of_the_whole_by_exactly_the_time_that_ran_is_whole() {
    assert_eq!(read(Some(LEAST), Duration::ZERO), Wait::Whole);
}

#[test]
fn a_wait_short_of_the_whole_by_more_than_the_time_that_ran_is_other() {
    let wait = Duration::from_millis(992_999);

    assert_eq!(read(Some(wait), SKEW), Wait::Other(wait));
}

#[test]
fn the_whole_itself_is_whole_without_any_skew() {
    assert_eq!(read(Some(WHOLE), Duration::ZERO), Wait::Whole);
}

#[test]
fn a_wait_past_the_whole_is_other_when_no_skew_is_allowed() {
    let wait = WHOLE + Duration::from_millis(1);

    assert_eq!(read(Some(wait), Duration::ZERO), Wait::Other(wait));
}

#[test]
fn a_wait_past_the_whole_by_exactly_the_skew_is_whole() {
    assert_eq!(read(Some(WHOLE + SKEW), SKEW), Wait::Whole);
}

#[test]
fn a_wait_past_the_whole_by_more_than_the_skew_is_other() {
    let wait = WHOLE + SKEW + Duration::from_millis(1);

    assert_eq!(read(Some(wait), SKEW), Wait::Other(wait));
}
