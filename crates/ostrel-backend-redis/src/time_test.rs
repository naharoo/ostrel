use ostrel_backend::BackendError;

use super::*;
use crate::error::RedisBackendError;

fn prefix() -> KeyPrefix {
    KeyPrefix::new("a:").unwrap()
}

fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

#[test]
fn backend_time_follows_readings_forward() {
    let time = NonDecreasing::default();

    assert_eq!(time.observe(ts(10)), ts(10));
    assert_eq!(time.observe(ts(12)), ts(12));
}

#[test]
fn backend_time_never_goes_back_when_redis_time_does() {
    let time = NonDecreasing::default();

    let readings = [
        time.observe(ts(10)),
        time.observe(ts(5)),
        time.observe(ts(12)),
    ];

    assert_eq!(readings, [ts(10), ts(10), ts(12)]);
}

#[test]
fn a_redis_time_reply_is_backend_time() {
    assert_eq!(
        ts_from_reply(1_767_225_600_000_000).unwrap(),
        ts(1_767_225_600_000_000)
    );
}

#[test]
fn a_redis_time_reply_before_the_epoch_is_an_internal_error() {
    let error = ts_from_reply(-1).unwrap_err();

    let BackendError::Internal { source } = &error else {
        panic!("expected an internal error, got {error:?}");
    };
    assert_eq!(
        source.downcast_ref::<RedisBackendError>(),
        Some(&RedisBackendError::TimeOutOfRange { unix_micros: -1 })
    );
}

#[test]
fn scripts_read_redis_time_and_get_no_time_argument() {
    let source = TimeSource::Redis;

    assert_eq!(
        source.prelude(&prefix()),
        include_str!("scripts/time_redis.lua")
    );
    assert_eq!(source.script_time_arg(), None);
}

#[cfg(feature = "test-clock")]
mod test_clock {
    use std::sync::Arc;
    use std::time::Duration;

    use ostrel_backend::ManualClock;

    use super::*;

    #[test]
    fn under_an_injected_clock_scripts_read_the_time_argument() {
        let source = TimeSource::Injected(Arc::new(ManualClock::new(ts(1_000))));

        assert_eq!(
            source.prelude(&prefix()),
            format!(
                "local INJECTED_TIME_KEY = \"\\97\\58\\116\\105\\109\\101\\58\\105\\110\\106\\101\\99\\116\\101\\100\"\n{}",
                include_str!("scripts/time_injected.lua")
            )
        );
    }

    #[test]
    fn the_time_argument_is_the_clock_reading_in_microseconds() {
        let clock = Arc::new(ManualClock::new(ts(1_000)));
        let source = TimeSource::Injected(Arc::clone(&clock) as Arc<dyn Clock>);

        assert_eq!(source.script_time_arg(), Some("1000".to_owned()));
        clock.advance(Duration::from_micros(5)).unwrap();
        assert_eq!(source.script_time_arg(), Some("1005".to_owned()));
    }

    static PROCESS_CLOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn a_connection_reads_redis_time_when_no_process_clock_is_installed() {
        let _held = PROCESS_CLOCK.lock().unwrap_or_else(PoisonError::into_inner);
        remove_process_clock();

        let source = TimeSource::for_connection();

        assert_eq!(
            source.prelude(&prefix()),
            include_str!("scripts/time_redis.lua")
        );
    }

    #[test]
    fn a_connection_reads_the_process_clock_when_one_is_installed() {
        let _held = PROCESS_CLOCK.lock().unwrap_or_else(PoisonError::into_inner);
        install_process_clock(Arc::new(ManualClock::new(ts(1_000))));

        let source = TimeSource::for_connection();
        remove_process_clock();

        assert_eq!(
            source.prelude(&prefix()),
            format!(
                "local INJECTED_TIME_KEY = \"\\97\\58\\116\\105\\109\\101\\58\\105\\110\\106\\101\\99\\116\\101\\100\"\n{}",
                include_str!("scripts/time_injected.lua")
            )
        );
        assert_eq!(source.script_time_arg(), Some("1000".to_owned()));
    }

    #[test]
    fn installing_a_process_clock_replaces_the_one_before_it() {
        let _held = PROCESS_CLOCK.lock().unwrap_or_else(PoisonError::into_inner);
        install_process_clock(Arc::new(ManualClock::new(ts(1_000))));
        install_process_clock(Arc::new(ManualClock::new(ts(2_000))));

        let source = TimeSource::for_connection();
        remove_process_clock();

        assert_eq!(source.script_time_arg(), Some("2000".to_owned()));
    }
}
