use std::time::Duration;

use ostrel_backend::BackendError;
use ostrel_proto::identifiers::Ts;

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

/// Why a ttl cannot become an expiry time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum TtlError {
    #[error("a ttl must be longer than zero")]
    Zero,
    #[error("a ttl of {ttl:?} is not a whole number of microseconds")]
    NotWholeMicroseconds { ttl: Duration },
    #[error("a ttl of {ttl:?} from {from} ends beyond the backend time range")]
    OutOfRange { from: Ts, ttl: Duration },
}

impl From<TtlError> for BackendError {
    fn from(error: TtlError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

/// When something that lives for `ttl` from `now` expires. A ttl is never rounded, so one finer than Backend
/// time's microseconds is rejected rather than shortened or lengthened.
pub(crate) fn expires_at(now: Ts, ttl: Duration) -> Result<Ts, TtlError> {
    if ttl.is_zero() {
        return Err(TtlError::Zero);
    }
    if !ttl.subsec_nanos().is_multiple_of(1_000) {
        return Err(TtlError::NotWholeMicroseconds { ttl });
    }
    i64::try_from(ttl.as_micros())
        .ok()
        .and_then(|ttl_micros| now.unix_micros().checked_add(ttl_micros))
        .and_then(|end_micros| Ts::try_from(end_micros).ok())
        .ok_or(TtlError::OutOfRange { from: now, ttl })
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
