use super::*;

const WHOLE: Duration = Duration::from_secs(1000);

fn read(retry_after: Option<Duration>) -> Wait {
    Wait::of(retry_after, WHOLE)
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
fn a_wait_short_of_the_whole_by_a_microsecond_is_other() {
    let wait = WHOLE.checked_sub(Duration::from_micros(1)).unwrap();

    assert_eq!(read(Some(wait)), Wait::Other(wait));
}

#[test]
fn a_wait_short_of_the_whole_by_a_second_is_other() {
    let wait = WHOLE.checked_sub(Duration::from_secs(1)).unwrap();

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
