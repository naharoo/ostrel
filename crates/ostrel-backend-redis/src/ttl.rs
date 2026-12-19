use std::time::Duration;

use ostrel_backend::types::check_time_range;
use ostrel_backend::{BackendError, Result};
use ostrel_gateway_proto::identifiers::Ts;

use crate::reply::Fields;

/// The largest integer a Lua number (a double) and a sorted-set score hold exactly: 2^53. Scripts compute
/// times, sequences and revision numbers as Lua numbers, so Backend time, every ttl and the contracts
/// sequence stay within it.
pub(crate) const MAX_EXACT_INTEGER: i64 = ostrel_backend::types::MAX_BACKEND_TIME_MICROS;

/// Whether scripts hold `at` exactly, as a Lua number and a sorted-set score.
pub(crate) fn is_within_time_range(at: Ts) -> bool {
    check_time_range(at).is_ok()
}

pub(crate) use ostrel_backend::types::{Ttl, TtlError};

pub(crate) fn ttl(duration: Duration) -> Result<Ttl, TtlError> {
    Ttl::within_range(duration, MAX_EXACT_INTEGER.unsigned_abs().into())
}

/// The rejection of a script that found the ttl ends beyond the time range: its reply carries the time it
/// started from.
pub(crate) fn beyond_range(ttl: Ttl, reply: &mut Fields) -> BackendError {
    match reply.ts() {
        Ok(from) => TtlError::EndsBeyondRange {
            from,
            ttl: ttl.duration(),
        }
        .into(),
        Err(unreadable) => unreadable,
    }
}

#[cfg(test)]
#[path = "ttl_test.rs"]
mod ttl_test;
