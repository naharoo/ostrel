use super::*;
use crate::test_support::{parse_section, section_error};
use crate::{ByteSize, ConfigDuration};

#[test]
fn caps_defaults_match_the_spec() {
    let caps: CapsConfig = parse_section("{}");
    assert_eq!(
        caps,
        CapsConfig {
            max_timeout: ConfigDuration::from_hours(4),
            max_attempt_timeout: None,
            max_wait_for_responder: ConfigDuration::from_hours(1),
            max_retry_attempts: 10,
            max_redeliveries: 10,
            max_request_bytes: ByteSize::from_mib(16),
            max_response_bytes: ByteSize::from_mib(16),
            max_cached_result_bytes: ByteSize::from_mib(4),
            max_dedup_window: ConfigDuration::from_hours(168),
            max_result_retention: ConfigDuration::from_hours(24),
            max_stream_window_items: 4096,
            max_stream_window_bytes: ByteSize::from_mib(64),
            max_item_bytes: ByteSize::from_mib(16),
            max_idle_timeout: ConfigDuration::from_hours(24),
            max_capacity_per_session: 1024,
            max_group_max_in_flight: None,
        }
    );
}

#[test]
fn max_group_max_in_flight_is_read_when_set() {
    let caps: CapsConfig = parse_section("max_group_max_in_flight: 500\n");
    assert_eq!(caps.max_group_max_in_flight, Some(500));
}

#[test]
fn max_attempt_timeout_defaults_to_max_timeout() {
    let caps: CapsConfig = parse_section("max_timeout: 2h\n");
    assert_eq!(caps.max_attempt_timeout(), ConfigDuration::from_hours(2));
}

#[test]
fn explicit_max_attempt_timeout_is_kept() {
    let caps: CapsConfig = parse_section("max_timeout: 2h\nmax_attempt_timeout: 10m\n");
    assert_eq!(caps.max_attempt_timeout(), ConfigDuration::from_mins(10));
}

#[test]
fn caps_sizes_accept_integers_and_iec_strings() {
    let caps: CapsConfig = parse_section("max_request_bytes: 1048576\nmax_response_bytes: 2MiB\n");
    assert_eq!(caps.max_request_bytes, ByteSize::from_mib(1));
    assert_eq!(caps.max_response_bytes, ByteSize::from_mib(2));
}

#[test]
fn caps_size_rejects_negative_integer() {
    let error = section_error::<CapsConfig>("max_request_bytes: -1\n");
    assert_eq!(
        error.location(),
        Some(crate::Location { line: 1, column: 1 })
    );
}

#[test]
fn caps_count_rejects_value_beyond_u32() {
    let error = section_error::<CapsConfig>("max_retry_attempts: 4294967296\n");
    assert_eq!(
        error.location(),
        Some(crate::Location {
            line: 1,
            column: 21
        })
    );
}
