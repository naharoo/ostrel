use std::time::Duration;

pub(crate) use ostrel_backend::types::{TtlError, expires_at};
use ostrel_gateway_proto::identifiers::Ts;

/// The latest Backend time handed out, which keeps Backend time non-decreasing even when the clock steps back.
#[derive(Debug, Default)]
pub(crate) struct TimeState {
    latest: Option<Ts>,
}

impl TimeState {
    /// Backend time for a clock reading: the reading, unless an earlier observation was later.
    pub(crate) fn observe(&mut self, clock_now: Ts) -> Ts {
        let now = self
            .latest
            .map_or(clock_now, |latest| latest.max(clock_now));
        self.latest = Some(now);
        now
    }
}

/// When a timer started at `now` comes due; never, if that is beyond Backend time.
pub(crate) fn due_after(now: Ts, timer: Duration) -> Option<Ts> {
    expires_at(now, timer).ok()
}

/// Until when something kept for `retention` from `now` is kept: from `now` on for no retention, and for ever if
/// that is beyond Backend time. Whole microseconds count; a retention comes in milliseconds.
pub(crate) fn retained_until(now: Ts, retention: Duration) -> Option<Ts> {
    i64::try_from(retention.as_micros())
        .ok()
        .and_then(|retention_micros| now.unix_micros().checked_add(retention_micros))
        .and_then(|end_micros| Ts::try_from(end_micros).ok())
}

#[cfg(test)]
#[path = "time_test.rs"]
mod time_test;
