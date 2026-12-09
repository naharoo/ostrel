use proptest::prelude::*;

use super::*;

#[test]
fn ts_holds_unix_epoch_microseconds() {
    let ts = Ts::try_from(1_733_241_600_123_456).unwrap();

    assert_eq!(ts.unix_micros(), 1_733_241_600_123_456);
}

#[test]
fn ts_accepts_the_unix_epoch() {
    assert_eq!(Ts::try_from(0), Ok(Ts::UNIX_EPOCH));
    assert_eq!(Ts::UNIX_EPOCH.unix_micros(), 0);
}

#[test]
fn ts_accepts_maximum() {
    assert_eq!(Ts::try_from(i64::MAX).unwrap().unix_micros(), i64::MAX);
}

#[test]
fn ts_rejects_one_microsecond_before_the_unix_epoch() {
    assert_eq!(
        Ts::try_from(-1),
        Err(TsError::BeforeUnixEpoch { unix_micros: -1 })
    );
}

#[test]
fn ts_rejects_minimum() {
    assert_eq!(
        Ts::try_from(i64::MIN),
        Err(TsError::BeforeUnixEpoch {
            unix_micros: i64::MIN
        })
    );
}

#[test]
fn ts_orders_chronologically() {
    assert!(Ts::try_from(999).unwrap() < Ts::try_from(1_000).unwrap());
}

#[test]
fn ts_displays_unix_epoch_microseconds() {
    assert_eq!(
        Ts::try_from(1_733_241_600_123_456).unwrap().to_string(),
        "1733241600123456"
    );
}

proptest! {
    #[test]
    fn ts_round_trips_every_non_negative_value(unix_micros in 0..=i64::MAX) {
        prop_assert_eq!(Ts::try_from(unix_micros).map(Ts::unix_micros), Ok(unix_micros));
    }

    #[test]
    fn ts_rejects_every_negative_value(unix_micros in i64::MIN..0) {
        prop_assert_eq!(Ts::try_from(unix_micros), Err(TsError::BeforeUnixEpoch { unix_micros }));
    }
}

#[test]
fn ts_becomes_the_wire_timestamp_of_the_same_microsecond() {
    let ts = Ts::try_from(1_733_241_600_123_456).unwrap();

    assert_eq!(
        prost_types::Timestamp::from(ts),
        prost_types::Timestamp {
            seconds: 1_733_241_600,
            nanos: 123_456_000,
        }
    );
    assert_eq!(
        prost_types::Timestamp::from(Ts::UNIX_EPOCH),
        prost_types::Timestamp {
            seconds: 0,
            nanos: 0,
        }
    );
}
