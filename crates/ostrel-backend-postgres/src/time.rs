#[cfg(feature = "test-clock")]
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

#[cfg(feature = "test-clock")]
use ostrel_backend::Clock;
use ostrel_values::Ts;

use crate::error::PostgresBackendError;

/// Where Backend time comes from.
pub(crate) enum TimeSource {
    /// The database's clock, never a node's, so all nodes compare against one time.
    Database,
    /// The conformance suite's clock.
    #[cfg(feature = "test-clock")]
    Injected(Arc<dyn Clock>),
}

impl TimeSource {
    /// The injected clock's reading, if that is the source.
    #[cfg(feature = "test-clock")]
    pub(crate) fn injected(&self) -> Option<Ts> {
        match self {
            Self::Database => None,
            Self::Injected(clock) => Some(clock.now()),
        }
    }
}

/// Keeps the Backend time a node reports from going back when the database host's clock steps back.
#[derive(Debug, Default)]
pub(crate) struct NonDecreasing {
    latest: AtomicI64,
}

impl NonDecreasing {
    pub(crate) fn observe(&self, reading: Ts) -> Ts {
        let previous = self
            .latest
            .fetch_max(reading.unix_micros(), Ordering::Relaxed);
        if previous > reading.unix_micros() {
            Ts::try_from(previous).unwrap_or(reading)
        } else {
            reading
        }
    }
}

pub(crate) fn ts_from_micros(unix_micros: i64) -> Result<Ts, PostgresBackendError> {
    Ts::try_from(unix_micros)
        .map_err(|_before_epoch| PostgresBackendError::TimeOutOfRange { unix_micros })
}

#[cfg(test)]
#[path = "time_test.rs"]
mod time_test;
