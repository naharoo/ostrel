//! The clock a driver fills the time seam of an SDK with: it stands still until it is advanced, says which timers
//! are asleep, and counts, per timer name, the waits that began and ended.

use std::collections::BTreeMap;
use std::time::Duration;

use ostrel_sdk::Time;

/// What a clock counts about its timers, by timer name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Waits {
    pub asleep: BTreeMap<String, u64>,
    pub began: BTreeMap<String, u64>,
    pub ended: BTreeMap<String, u64>,
}

/// A manual clock.
#[derive(Clone, Default)]
pub struct ManualClock {}

impl ManualClock {
    pub fn new() -> Self {
        Self {}
    }

    /// The handle an SDK reads this clock through.
    pub fn time(&self) -> Time {
        Time::runtime()
    }

    /// The time the clock has been advanced by in all.
    pub fn elapsed(&self) -> Duration {
        Duration::ZERO
    }

    /// Moves the clock ahead by `by` and wakes every timer it reaches.
    pub fn advance(&self, by: Duration) {
        let _ = by;
    }

    pub fn waits(&self) -> Waits {
        Waits::default()
    }

    /// Completes once at least `count` timers named `wait` are asleep, or `count` began since the last advance and
    /// none is asleep, which is what a wait of no time looks like.
    pub async fn settled(&self, wait: &str, count: u64) {
        let _ = (wait, count);
    }
}

impl ostrel_sdk::TimeSource for ManualClock {
    fn now(&self) -> ostrel_sdk::Moment {
        ostrel_sdk::Moment::START
    }

    fn wall(&self) -> std::time::SystemTime {
        std::time::SystemTime::UNIX_EPOCH
    }

    fn sleep_until(&self, wait: ostrel_sdk::Wait, until: ostrel_sdk::Moment) -> ostrel_sdk::Sleep {
        let _ = (wait, until);
        Box::pin(async {})
    }
}

#[cfg(test)]
#[path = "manual_clock_test.rs"]
mod manual_clock_test;
