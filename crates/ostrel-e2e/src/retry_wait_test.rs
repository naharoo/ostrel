use super::*;

#[test]
fn a_stopwatch_has_run_the_time_between_its_start_and_a_later_instant() {
    let start = Instant::now();
    let later = start + Duration::from_millis(1500);

    assert_eq!(
        Stopwatch::started(start).ran_at(later),
        Duration::from_millis(1500)
    );
}

#[test]
fn a_stopwatch_read_at_its_start_has_run_nothing() {
    let start = Instant::now();

    assert_eq!(Stopwatch::started(start).ran_at(start), Duration::ZERO);
}

const WHOLE: Duration = Duration::from_secs(1000);
const RAN: Duration = Duration::from_secs(7);
/// The whole less the time that ran, which is the least a wait may be.
const LEAST: Duration = Duration::from_secs(993);

fn read(retry_after: Option<Duration>) -> Wait {
    Wait::of(retry_after, WHOLE, RAN)
}

#[test]
fn no_retry_after_is_none() {
    assert_eq!(read(None), Wait::None);
}

#[test]
fn a_retry_after_of_zero_is_zero() {
    assert_eq!(read(Some(Duration::ZERO)), Wait::Zero);
}

#[test]
fn a_wait_short_of_the_whole_by_exactly_the_time_that_ran_is_whole() {
    assert_eq!(read(Some(LEAST)), Wait::Whole);
}

#[test]
fn a_wait_short_of_the_whole_by_more_than_the_time_that_ran_is_other() {
    let wait = Duration::from_millis(992_999);

    assert_eq!(read(Some(wait)), Wait::Other(wait));
}

#[test]
fn the_whole_itself_is_whole() {
    assert_eq!(read(Some(WHOLE)), Wait::Whole);
}

#[test]
fn a_wait_past_the_whole_is_other() {
    let wait = WHOLE + Duration::from_millis(1);

    assert_eq!(read(Some(wait)), Wait::Other(wait));
}
