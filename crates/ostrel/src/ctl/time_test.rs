use super::*;

#[test]
fn the_epoch_is_midnight_of_1970() {
    assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
}

#[test]
fn whole_seconds_print_without_a_fraction() {
    assert_eq!(rfc3339(1_700_000_000_000_000), "2023-11-14T22:13:20Z");
}

#[test]
fn microseconds_print_as_six_digits() {
    assert_eq!(
        rfc3339(1_700_000_000_123_456),
        "2023-11-14T22:13:20.123456Z"
    );
    assert_eq!(
        rfc3339(1_700_000_000_000_001),
        "2023-11-14T22:13:20.000001Z"
    );
}

#[test]
fn a_leap_day_is_a_day() {
    assert_eq!(rfc3339(1_709_208_000_000_000), "2024-02-29T12:00:00Z");
}

#[test]
fn a_time_before_the_epoch_counts_back() {
    assert_eq!(rfc3339(-1_000_000), "1969-12-31T23:59:59Z");
    assert_eq!(rfc3339(-1), "1969-12-31T23:59:59.999999Z");
}

#[test]
fn the_last_second_of_the_year_9999_is_kept() {
    assert_eq!(rfc3339(253_402_300_799_000_000), "9999-12-31T23:59:59Z");
}

#[test]
fn the_clock_is_read_as_whole_seconds_rounded_down() {
    use ostrel_backend::ManualClock;
    use ostrel_gateway_proto::identifiers::Ts;

    let clock = ManualClock::new(Ts::try_from(1_700_000_000_999_999_i64).expect("a time"));

    assert_eq!(unix_seconds(&clock), 1_700_000_000);
}
