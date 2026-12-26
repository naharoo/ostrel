use std::time::Duration;

use ostrel_backend::types::{MAX_BACKEND_TIME_MICROS, Ttl, TtlError};
use ostrel_backend::{BackendError, Result};
use ostrel_values::Ts;

use crate::time::ts_from_micros;

/// A ttl the Backend represents, in microseconds as a function takes it.
pub(crate) fn ttl_micros(ttl: Duration, function: &'static str) -> Result<i64> {
    let ttl = Ttl::within_range(ttl, MAX_BACKEND_TIME_MICROS.unsigned_abs().into())?;
    i64::try_from(ttl.micros())
        .map_err(|_beyond| crate::functions::unexpected(function, "a ttl in range"))
}

/// The refusal of a lease that ends beyond the time range, read from the time the function started it from.
pub(crate) fn beyond_range(from_micros: i64, ttl: Duration) -> Result<BackendError> {
    Ok(TtlError::EndsBeyondRange {
        from: ts_from_micros(from_micros)?,
        ttl,
    }
    .into())
}

/// A time a function answered.
pub(crate) fn instant(micros: i64) -> Result<Ts> {
    Ok(ts_from_micros(micros)?)
}

#[cfg(test)]
#[path = "ttl_test.rs"]
mod ttl_test;
