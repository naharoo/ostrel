use std::time::Duration;

use ostrel_backend::{BackendError, Result};
use ostrel_proto::identifiers::Ts;

use crate::reply::Fields;

/// The largest integer a Lua number (a double) and a sorted-set score hold exactly: 2^53. Scripts compute
/// times, sequences and revision numbers as Lua numbers, so Backend time, every ttl and the contracts
/// sequence stay within it.
pub(crate) const MAX_EXACT_INTEGER: i64 = 1 << 53;

/// Whether scripts hold `at` exactly, as a Lua number and a sorted-set score.
pub(crate) fn is_within_time_range(at: Ts) -> bool {
    at.unix_micros() <= MAX_EXACT_INTEGER
}

/// How long a lease, a node record or a claimed expiry entry lives: longer than zero, a whole number of
/// microseconds, and within the times scripts represent exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ttl(Duration);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum TtlError {
    #[error("a ttl must be longer than zero")]
    Zero,
    #[error("a ttl of {ttl:?} is not a whole number of microseconds")]
    NotWholeMicroseconds { ttl: Duration },
    #[error("a ttl of {ttl:?} is longer than the backend time range")]
    TooLong { ttl: Duration },
    #[error("a ttl of {ttl:?} from {from} ends beyond the backend time range")]
    EndsBeyondRange { from: Ts, ttl: Duration },
}

impl From<TtlError> for BackendError {
    fn from(error: TtlError) -> Self {
        Self::Invalid {
            detail: error.to_string(),
        }
    }
}

impl Ttl {
    /// A ttl is never rounded: one finer than Backend time's microseconds is rejected.
    pub(crate) fn new(ttl: Duration) -> Result<Self, TtlError> {
        if ttl.is_zero() {
            return Err(TtlError::Zero);
        }
        if !ttl.subsec_nanos().is_multiple_of(1_000) {
            return Err(TtlError::NotWholeMicroseconds { ttl });
        }
        if ttl.as_micros() > MAX_EXACT_INTEGER.unsigned_abs().into() {
            return Err(TtlError::TooLong { ttl });
        }
        Ok(Self(ttl))
    }

    /// The ttl in microseconds, as scripts take it.
    pub(crate) fn micros(self) -> u128 {
        self.0.as_micros()
    }

    /// The rejection of a script that found the ttl ends beyond the time range: its reply carries the time it
    /// started from.
    pub(crate) fn beyond_range(self, reply: &mut Fields) -> BackendError {
        match reply.ts() {
            Ok(from) => TtlError::EndsBeyondRange { from, ttl: self.0 }.into(),
            Err(unreadable) => unreadable,
        }
    }
}

#[cfg(test)]
#[path = "ttl_test.rs"]
mod ttl_test;
