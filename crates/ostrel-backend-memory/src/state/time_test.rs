use ostrel_backend::BackendError;

use super::*;

fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

#[test]
fn the_first_observation_is_the_clock_time() {
    let mut time = TimeState::default();

    assert_eq!(time.observe(ts(7)), ts(7));
}

#[test]
fn a_later_clock_time_is_backend_time() {
    let mut time = TimeState::default();
    time.observe(ts(7));

    assert_eq!(time.observe(ts(9)), ts(9));
}

#[test]
fn the_same_clock_time_is_backend_time() {
    let mut time = TimeState::default();
    time.observe(ts(7));

    assert_eq!(time.observe(ts(7)), ts(7));
}

#[test]
fn an_earlier_clock_time_keeps_the_latest_backend_time() {
    let mut time = TimeState::default();
    time.observe(ts(7));

    assert_eq!(time.observe(ts(3)), ts(7));
}

#[test]
fn backend_time_moves_on_once_the_clock_passes_it_again() {
    let mut time = TimeState::default();
    time.observe(ts(7));
    time.observe(ts(3));

    assert_eq!(time.observe(ts(8)), ts(8));
}

#[test]
fn a_ttl_expires_that_long_after_now() {
    assert_eq!(
        expires_at(ts(1_000), Duration::from_millis(15)),
        Ok(ts(16_000))
    );
}

#[test]
fn a_ttl_of_one_microsecond_expires_one_microsecond_later() {
    assert_eq!(expires_at(ts(7), Duration::from_micros(1)), Ok(ts(8)));
}

#[test]
fn a_zero_ttl_is_rejected() {
    assert_eq!(expires_at(ts(7), Duration::ZERO), Err(TtlError::Zero));
}

#[test]
fn a_ttl_with_a_fraction_of_a_microsecond_is_rejected() {
    let ttl = Duration::from_nanos(1_500);

    assert_eq!(
        expires_at(ts(7), ttl),
        Err(TtlError::NotWholeMicroseconds { ttl })
    );
}

#[test]
fn a_ttl_ending_after_the_largest_backend_time_is_rejected() {
    let ttl = Duration::from_micros(2);
    let from = ts(i64::MAX - 1);

    assert_eq!(
        expires_at(from, ttl),
        Err(TtlError::OutOfRange { from, ttl })
    );
}

#[test]
fn a_ttl_ending_at_the_largest_backend_time_is_accepted() {
    assert_eq!(
        expires_at(ts(i64::MAX - 1), Duration::from_micros(1)),
        Ok(ts(i64::MAX))
    );
}

#[test]
fn a_ttl_beyond_i64_microseconds_is_rejected() {
    let from = ts(0);
    let ttl = Duration::from_secs(u64::MAX);

    assert_eq!(
        expires_at(from, ttl),
        Err(TtlError::OutOfRange { from, ttl })
    );
}

#[test]
fn a_rejected_ttl_is_an_invalid_argument() {
    let error = BackendError::from(TtlError::Zero);

    assert!(
        matches!(&error, BackendError::Invalid { detail } if detail == "a ttl must be longer than zero"),
        "{error:?}"
    );
}

#[test]
fn a_timer_comes_due_its_duration_later() {
    assert_eq!(due_after(ts(7), Duration::from_micros(5)), Some(ts(12)));
}

#[test]
fn a_timer_that_would_end_beyond_backend_time_never_comes_due() {
    assert_eq!(due_after(ts(i64::MAX - 1), Duration::from_micros(5)), None);
    assert_eq!(due_after(ts(7), Duration::MAX), None);
}

#[test]
fn something_kept_for_a_while_is_kept_until_that_long_after_now() {
    assert_eq!(
        retained_until(ts(10), Duration::from_micros(5)),
        Some(ts(15))
    );
}

#[test]
fn something_kept_for_no_time_stops_being_kept_at_once() {
    assert_eq!(retained_until(ts(10), Duration::ZERO), Some(ts(10)));
}

#[test]
fn something_kept_beyond_the_backend_time_range_is_kept_for_ever() {
    assert_eq!(retained_until(ts(10), Duration::MAX), None);
    assert_eq!(retained_until(ts(i64::MAX), Duration::from_micros(1)), None);
}
