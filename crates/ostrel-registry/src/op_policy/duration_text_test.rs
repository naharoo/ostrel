use std::time::Duration;

use super::*;

#[test]
fn placeholder_parses_each_unit() {
    assert_eq!(
        placeholder_parse_duration("100ms"),
        Some(Duration::from_millis(100))
    );
    assert_eq!(
        placeholder_parse_duration("30s"),
        Some(Duration::from_secs(30))
    );
    assert_eq!(
        placeholder_parse_duration("5m"),
        Some(Duration::from_mins(5))
    );
    assert_eq!(
        placeholder_parse_duration("4h"),
        Some(Duration::from_hours(4))
    );
    assert_eq!(
        placeholder_parse_duration("7d"),
        Some(Duration::from_hours(7 * 24))
    );
}

#[test]
fn placeholder_sums_space_separated_parts() {
    assert_eq!(
        placeholder_parse_duration("4h 1ms"),
        Some(Duration::from_hours(4) + Duration::from_millis(1))
    );
}

#[test]
fn placeholder_accepts_a_bare_zero() {
    assert_eq!(placeholder_parse_duration("0"), Some(Duration::ZERO));
    assert_eq!(placeholder_parse_duration("0s"), Some(Duration::ZERO));
}

#[test]
fn placeholder_rejects_text_that_is_not_a_duration() {
    for text in [
        "", " ", "soon", "30", "s", "1.5s", "-1s", "1 s", "1w", "1s ",
    ] {
        assert_eq!(placeholder_parse_duration(text), None, "{text:?}");
    }
}

#[test]
fn placeholder_rejects_overflow() {
    assert_eq!(placeholder_parse_duration("99999999999999999999d"), None);
}

#[test]
fn placeholder_formats_in_the_largest_units() {
    assert_eq!(placeholder_format_duration(Duration::ZERO), "0s");
    assert_eq!(
        placeholder_format_duration(Duration::from_mins(90)),
        "1h 30m"
    );
    assert_eq!(
        placeholder_format_duration(Duration::from_hours(4) + Duration::from_millis(1)),
        "4h 1ms"
    );
    assert_eq!(
        placeholder_format_duration(Duration::from_hours(7 * 24)),
        "7d"
    );
}
