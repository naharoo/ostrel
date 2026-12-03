use redis::Value;

use super::*;
use crate::scripts::ScriptName;

fn invalid_detail(error: BackendError) -> String {
    let BackendError::Invalid { detail } = error else {
        panic!("expected an invalid request, got {error:?}");
    };
    detail
}

#[test]
fn the_exact_integer_limit_is_two_to_the_53rd() {
    assert_eq!(MAX_EXACT_INTEGER, 9_007_199_254_740_992);
}

#[test]
fn a_ttl_of_whole_microseconds_is_taken_in_microseconds() {
    assert_eq!(
        Ttl::new(Duration::from_secs(15)).unwrap().micros(),
        15_000_000
    );
    assert_eq!(Ttl::new(Duration::from_micros(1)).unwrap().micros(), 1);
}

#[test]
fn a_zero_ttl_is_rejected() {
    assert_eq!(Ttl::new(Duration::ZERO), Err(TtlError::Zero));
}

#[test]
fn a_ttl_finer_than_a_microsecond_is_rejected_rather_than_rounded() {
    let ttl = Duration::from_nanos(1_500);

    assert_eq!(Ttl::new(ttl), Err(TtlError::NotWholeMicroseconds { ttl }));
}

#[test]
fn a_ttl_up_to_the_exact_integer_limit_is_accepted() {
    let longest = Duration::from_micros(MAX_EXACT_INTEGER.unsigned_abs());

    assert_eq!(
        Ttl::new(longest).unwrap().micros(),
        u128::from(MAX_EXACT_INTEGER.unsigned_abs())
    );
}

#[test]
fn a_ttl_beyond_the_exact_integer_limit_is_too_long() {
    let too_long = Duration::from_micros(MAX_EXACT_INTEGER.unsigned_abs() + 1);

    assert_eq!(Ttl::new(too_long), Err(TtlError::TooLong { ttl: too_long }));
    let longest_duration = Duration::from_secs(u64::MAX);
    assert_eq!(
        Ttl::new(longest_duration),
        Err(TtlError::TooLong {
            ttl: longest_duration
        })
    );
}

#[test]
fn a_rejected_ttl_is_an_invalid_request_saying_why() {
    let from = Ts::try_from(1_000).unwrap();
    let ttl = Duration::from_secs(1);
    let cases = [
        (TtlError::Zero, "a ttl must be longer than zero".to_owned()),
        (
            TtlError::NotWholeMicroseconds {
                ttl: Duration::from_nanos(1_500),
            },
            "a ttl of 1.5µs is not a whole number of microseconds".to_owned(),
        ),
        (
            TtlError::TooLong { ttl },
            "a ttl of 1s is longer than the backend time range".to_owned(),
        ),
        (
            TtlError::EndsBeyondRange { from, ttl },
            "a ttl of 1s from 1000 ends beyond the backend time range".to_owned(),
        ),
    ];

    for (error, detail) in cases {
        assert_eq!(invalid_detail(error.into()), detail);
    }
}

#[test]
fn a_script_that_finds_the_ttl_ends_beyond_the_range_names_the_time_it_started_from() {
    let ttl = Ttl::new(Duration::from_secs(1)).unwrap();
    let mut reply = Fields::new(
        ScriptName::NodeHeartbeat,
        Value::Array(vec![Value::Int(42)]),
    )
    .unwrap();

    let error = ttl.beyond_range(&mut reply);

    assert_eq!(
        invalid_detail(error),
        "a ttl of 1s from 42 ends beyond the backend time range"
    );
}

#[test]
fn a_beyond_range_reply_without_a_time_is_unexpected() {
    let ttl = Ttl::new(Duration::from_secs(1)).unwrap();
    let mut reply = Fields::new(ScriptName::NodeHeartbeat, Value::Array(Vec::new())).unwrap();

    let error = ttl.beyond_range(&mut reply);

    let BackendError::Internal { source } = &error else {
        panic!("expected an internal error, got {error:?}");
    };
    assert_eq!(
        source.downcast_ref::<crate::error::RedisBackendError>(),
        Some(&crate::error::RedisBackendError::UnexpectedReply {
            script: "node_heartbeat",
            expected: "an integer",
            found: "nil".to_owned(),
        })
    );
}

#[test]
fn a_time_up_to_the_exact_integer_limit_is_within_the_time_range() {
    for micros in [0, 1, MAX_EXACT_INTEGER] {
        assert!(
            is_within_time_range(Ts::try_from(micros).unwrap()),
            "{micros}"
        );
    }
}

#[test]
fn a_time_beyond_the_exact_integer_limit_is_outside_the_time_range() {
    for micros in [MAX_EXACT_INTEGER + 1, i64::MAX] {
        assert!(
            !is_within_time_range(Ts::try_from(micros).unwrap()),
            "{micros}"
        );
    }
}
