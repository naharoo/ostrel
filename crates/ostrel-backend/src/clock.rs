use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ostrel_proto::identifiers::Ts;

/// The source of Backend time for adapters that have no clock of their own, such as the in-memory Backend.
pub trait Clock: Send + Sync {
    fn now(&self) -> Ts;
}

/// Backend time read from the host's system clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SystemClockError {
    #[error("system time is before the Unix epoch")]
    BeforeUnixEpoch,
    #[error("system time is beyond the largest backend time")]
    BeyondLargestTime,
}

impl Clock for SystemClock {
    #[expect(
        clippy::expect_used,
        reason = "a host clock outside 1970 to year 294247 is a broken host, not a recoverable condition"
    )]
    fn now(&self) -> Ts {
        ts_from_system_time(SystemTime::now())
            .expect("system time is within the backend time range")
    }
}

/// Truncates to whole microseconds, the resolution of backend time.
fn ts_from_system_time(time: SystemTime) -> Result<Ts, SystemClockError> {
    let since_epoch = time
        .duration_since(UNIX_EPOCH)
        .map_err(|_before_epoch| SystemClockError::BeforeUnixEpoch)?;
    i64::try_from(since_epoch.as_micros())
        .ok()
        .and_then(|unix_micros| Ts::try_from(unix_micros).ok())
        .ok_or(SystemClockError::BeyondLargestTime)
}

/// A clock that only tests move, and only forward, so Backend time stays non-decreasing.
#[derive(Debug)]
pub struct ManualClock {
    now: Mutex<Ts>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ManualClockError {
    #[error("cannot move the clock back from {current} µs to {requested} µs")]
    Backwards { current: Ts, requested: Ts },
    #[error("advancing {current} µs by {by:?} passes the largest backend time")]
    Overflow { current: Ts, by: Duration },
    #[error("cannot advance by {by:?}: backend time has whole microseconds only")]
    NotWholeMicroseconds { by: Duration },
}

impl ManualClock {
    pub fn new(start: Ts) -> Self {
        Self {
            now: Mutex::new(start),
        }
    }

    /// Moves the clock forward by `by` and returns the new time.
    pub fn advance(&self, by: Duration) -> Result<Ts, ManualClockError> {
        if !by.subsec_nanos().is_multiple_of(1_000) {
            return Err(ManualClockError::NotWholeMicroseconds { by });
        }
        let mut now = self.lock();
        let current = *now;
        let advanced = i64::try_from(by.as_micros())
            .ok()
            .and_then(|micros| current.unix_micros().checked_add(micros))
            .and_then(|unix_micros| Ts::try_from(unix_micros).ok())
            .ok_or(ManualClockError::Overflow { current, by })?;
        *now = advanced;
        Ok(advanced)
    }

    /// Moves the clock to `to`, which must not be earlier than the current time.
    pub fn set(&self, to: Ts) -> Result<(), ManualClockError> {
        let mut now = self.lock();
        if to < *now {
            return Err(ManualClockError::Backwards {
                current: *now,
                requested: to,
            });
        }
        *now = to;
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Ts> {
        // A `Ts` is replaced whole, so a panic elsewhere while the lock was held cannot leave it half-written.
        self.now
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Ts {
        *self.lock()
    }
}

#[cfg(test)]
#[path = "clock_test.rs"]
mod clock_test;
