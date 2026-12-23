use ostrel_backend::BackendError;

use super::*;

#[test]
fn a_ttl_is_sent_as_its_microseconds() {
    assert_eq!(
        ttl_micros(Duration::from_secs(15), "f").unwrap(),
        15_000_000
    );
    assert_eq!(ttl_micros(Duration::from_micros(1), "f").unwrap(), 1);
}

#[test]
fn the_longest_ttl_the_range_holds_is_accepted_and_one_microsecond_more_is_refused() {
    let longest = Duration::from_micros(MAX_BACKEND_TIME_MICROS.unsigned_abs());
    let beyond = longest + Duration::from_micros(1);

    assert_eq!(ttl_micros(longest, "f").unwrap(), MAX_BACKEND_TIME_MICROS);
    assert!(matches!(
        ttl_micros(beyond, "f"),
        Err(BackendError::Invalid { .. })
    ));
}

#[test]
fn a_ttl_of_zero_or_of_fractions_of_a_microsecond_is_refused() {
    assert!(matches!(
        ttl_micros(Duration::ZERO, "f"),
        Err(BackendError::Invalid { .. })
    ));
    assert!(matches!(
        ttl_micros(Duration::from_nanos(1_500), "f"),
        Err(BackendError::Invalid { .. })
    ));
}

#[test]
fn a_lease_that_ends_beyond_the_range_is_refused_naming_where_it_started_and_its_ttl() {
    let error = beyond_range(5_000_000, Duration::from_secs(3)).unwrap();

    assert_eq!(
        error.to_string(),
        "backend rejected the request as invalid: a ttl of 3s from 5000000 ends beyond the backend time range"
    );
}
