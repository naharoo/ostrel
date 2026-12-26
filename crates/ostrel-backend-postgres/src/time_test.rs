#[cfg(feature = "test-clock")]
use std::sync::Arc;

#[cfg(feature = "test-clock")]
use ostrel_backend::ManualClock;
use ostrel_values::Ts;

use super::*;
use crate::error::PostgresBackendError;

fn ts(micros: i64) -> Ts {
    Ts::try_from(micros).unwrap()
}

#[test]
fn a_reading_that_goes_back_is_held_at_the_latest_one() {
    let time = NonDecreasing::default();

    assert_eq!(time.observe(ts(5)), ts(5));
    assert_eq!(time.observe(ts(3)), ts(5));
    assert_eq!(time.observe(ts(5)), ts(5));
    assert_eq!(time.observe(ts(7)), ts(7));
    assert_eq!(time.observe(ts(6)), ts(7));
}

#[test]
fn a_reading_before_the_epoch_is_outside_the_backend_time_range() {
    let error = ts_from_micros(-1).unwrap_err();

    assert_eq!(
        error,
        PostgresBackendError::TimeOutOfRange { unix_micros: -1 }
    );
    assert_eq!(
        error.to_string(),
        "Postgres time -1 µs is outside the backend time range"
    );
}

#[test]
fn a_reading_in_the_range_is_a_time() {
    assert_eq!(
        ts_from_micros(1_767_225_600_000_000).unwrap(),
        ts(1_767_225_600_000_000)
    );
}

#[cfg(feature = "test-clock")]
#[test]
fn an_injected_clock_is_the_time_source_and_stands_still_with_it() {
    let clock = Arc::new(ManualClock::new(ts(1_000)));
    let shared: Arc<ManualClock> = Arc::clone(&clock);
    let source = TimeSource::Injected(shared);

    assert_eq!(source.injected(), Some(ts(1_000)));
    clock.advance(std::time::Duration::from_micros(5)).unwrap();
    assert_eq!(source.injected(), Some(ts(1_005)));
    assert_eq!(TimeSource::Database.injected(), None);
}

#[cfg(feature = "test-clock")]
mod process_clock {
    use std::sync::{Mutex, PoisonError};

    use ostrel_backend::Clock;

    use super::*;

    static PROCESS_CLOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn a_connection_reads_the_database_when_no_process_clock_is_installed() {
        let _held = PROCESS_CLOCK.lock().unwrap_or_else(PoisonError::into_inner);
        remove_process_clock();

        let source = TimeSource::for_connection();

        assert_eq!(source.injected(), None);
    }

    #[test]
    fn a_connection_reads_the_process_clock_when_one_is_installed() {
        let _held = PROCESS_CLOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let clock = Arc::new(ManualClock::new(ts(1_000)));
        install_process_clock(Arc::clone(&clock) as Arc<dyn Clock>);

        let source = TimeSource::for_connection();
        remove_process_clock();

        assert_eq!(source.injected(), Some(ts(1_000)));
        clock.advance(std::time::Duration::from_micros(5)).unwrap();
        assert_eq!(source.injected(), Some(ts(1_005)));
    }

    #[test]
    fn installing_a_process_clock_replaces_the_one_before_it() {
        let _held = PROCESS_CLOCK.lock().unwrap_or_else(PoisonError::into_inner);
        install_process_clock(Arc::new(ManualClock::new(ts(1_000))));
        install_process_clock(Arc::new(ManualClock::new(ts(2_000))));

        let source = TimeSource::for_connection();
        remove_process_clock();

        assert_eq!(source.injected(), Some(ts(2_000)));
    }
}

#[test]
fn the_crate_reports_whether_it_was_built_with_the_test_clock() {
    assert_eq!(
        crate::COMPILED_WITH_TEST_CLOCK,
        cfg!(feature = "test-clock")
    );
}
