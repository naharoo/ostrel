use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::*;

fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

#[test]
fn manual_clock_starts_at_its_start_time() {
    let clock = ManualClock::new(ts(1_000));

    assert_eq!(clock.now(), ts(1_000));
}

#[test]
fn manual_clock_advance_moves_forward_by_the_duration() {
    let clock = ManualClock::new(ts(1_000));

    let advanced = clock.advance(Duration::from_micros(1_500));

    assert_eq!(advanced, Ok(ts(2_500)));
    assert_eq!(clock.now(), ts(2_500));
}

#[test]
fn manual_clock_advance_by_zero_keeps_the_time() {
    let clock = ManualClock::new(ts(1_000));

    assert_eq!(clock.advance(Duration::ZERO), Ok(ts(1_000)));
    assert_eq!(clock.now(), ts(1_000));
}

#[test]
fn manual_clock_advance_reaches_the_largest_time() {
    let clock = ManualClock::new(ts(i64::MAX - 1));

    assert_eq!(clock.advance(Duration::from_micros(1)), Ok(ts(i64::MAX)));
}

#[test]
fn manual_clock_advance_rejects_passing_the_largest_time() {
    let clock = ManualClock::new(ts(i64::MAX - 1));
    let by = Duration::from_micros(2);

    assert_eq!(
        clock.advance(by),
        Err(ManualClockError::Overflow {
            current: ts(i64::MAX - 1),
            by
        })
    );
    assert_eq!(clock.now(), ts(i64::MAX - 1));
}

#[test]
fn manual_clock_advance_rejects_a_duration_beyond_the_time_range() {
    let clock = ManualClock::new(Ts::UNIX_EPOCH);

    assert_eq!(
        clock.advance(Duration::from_secs(u64::MAX)),
        Err(ManualClockError::Overflow {
            current: Ts::UNIX_EPOCH,
            by: Duration::from_secs(u64::MAX)
        })
    );
}

#[test]
fn manual_clock_advance_rejects_a_fraction_of_a_microsecond() {
    let clock = ManualClock::new(ts(1_000));
    let by = Duration::from_nanos(1_500);

    assert_eq!(
        clock.advance(by),
        Err(ManualClockError::NotWholeMicroseconds { by })
    );
    assert_eq!(clock.now(), ts(1_000));
}

#[test]
fn manual_clock_set_moves_forward_to_the_time() {
    let clock = ManualClock::new(ts(1_000));

    assert_eq!(clock.set(ts(5_000)), Ok(()));
    assert_eq!(clock.now(), ts(5_000));
}

#[test]
fn manual_clock_set_to_the_current_time_is_allowed() {
    let clock = ManualClock::new(ts(1_000));

    assert_eq!(clock.set(ts(1_000)), Ok(()));
    assert_eq!(clock.now(), ts(1_000));
}

#[test]
fn manual_clock_set_rejects_going_backwards() {
    let clock = ManualClock::new(ts(1_000));

    assert_eq!(
        clock.set(ts(999)),
        Err(ManualClockError::Backwards {
            current: ts(1_000),
            requested: ts(999)
        })
    );
    assert_eq!(clock.now(), ts(1_000));
}

#[test]
fn manual_clock_is_observed_through_the_clock_port() {
    let manual = Arc::new(ManualClock::new(ts(1_000)));
    let port: Arc<dyn Clock> = Arc::<ManualClock>::clone(&manual);

    manual.advance(Duration::from_micros(10)).unwrap();

    assert_eq!(port.now(), ts(1_010));
}

#[test]
fn system_time_at_the_unix_epoch_is_backend_time_zero() {
    assert_eq!(ts_from_system_time(UNIX_EPOCH), Ok(Ts::UNIX_EPOCH));
}

#[test]
fn system_time_converts_to_microseconds() {
    let time = UNIX_EPOCH + Duration::from_micros(1_700_000_000_123_456);

    assert_eq!(ts_from_system_time(time), Ok(ts(1_700_000_000_123_456)));
}

#[test]
fn system_time_drops_the_fraction_of_a_microsecond() {
    let time = UNIX_EPOCH + Duration::from_nanos(1_999);

    assert_eq!(ts_from_system_time(time), Ok(ts(1)));
}

#[test]
fn system_time_before_the_unix_epoch_is_rejected() {
    let time = UNIX_EPOCH - Duration::from_secs(1);

    assert_eq!(
        ts_from_system_time(time),
        Err(SystemClockError::BeforeUnixEpoch)
    );
}

#[test]
fn system_time_at_the_largest_backend_time_is_accepted() {
    let largest = i64::MAX.unsigned_abs();
    let time = UNIX_EPOCH
        .checked_add(Duration::from_micros(largest))
        .unwrap();

    assert_eq!(ts_from_system_time(time), Ok(ts(i64::MAX)));
}

#[test]
fn system_time_beyond_the_largest_backend_time_is_rejected() {
    let beyond = i64::MAX.unsigned_abs() + 1;
    let time = UNIX_EPOCH
        .checked_add(Duration::from_micros(beyond))
        .unwrap();

    assert_eq!(
        ts_from_system_time(time),
        Err(SystemClockError::BeyondLargestTime)
    );
}

#[test]
fn system_clock_reads_the_system_time() {
    let before = ts_from_system_time(SystemTime::now()).unwrap();

    let now = SystemClock.now();

    let after = ts_from_system_time(SystemTime::now()).unwrap();
    assert!(before <= now && now <= after);
}
