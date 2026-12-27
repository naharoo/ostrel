use std::sync::atomic::{AtomicI64, Ordering};
#[cfg(feature = "test-clock")]
use std::sync::{Arc, Mutex, PoisonError};

#[cfg(feature = "test-clock")]
use ostrel_backend::Clock;
use ostrel_values::Ts;

use crate::error::PostgresBackendError;

/// Where Backend time comes from.
#[derive(Clone)]
pub(crate) enum TimeSource {
    /// The database's clock, never a node's, so all nodes compare against one time.
    Database,
    /// The conformance suite's clock.
    #[cfg(feature = "test-clock")]
    Injected(Arc<dyn Clock>),
}

/// The clock a binary installed for its process, which every connection made after reads instead of the database.
///
/// It is a process-wide static, so it is safe only where each test has a process of its own, as under nextest, the
/// repository's only runner; two tests of one process would read each other's clock.
#[cfg(feature = "test-clock")]
static PROCESS_CLOCK: Mutex<Option<Arc<dyn Clock>>> = Mutex::new(None);

/// Makes every `PostgresBackend::connect` after this call read `clock` instead of the database's, as a binary
/// built for the end-to-end suite does at its start. A clock installed earlier is replaced.
#[cfg(feature = "test-clock")]
pub fn install_process_clock(clock: Arc<dyn Clock>) {
    *PROCESS_CLOCK.lock().unwrap_or_else(PoisonError::into_inner) = Some(clock);
}

/// Makes `PostgresBackend::connect` read the database's time again.
#[cfg(feature = "test-clock")]
pub fn remove_process_clock() {
    *PROCESS_CLOCK.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

impl TimeSource {
    /// The source a connection reads: the process clock when one was installed, the database otherwise.
    pub(crate) fn for_connection() -> Self {
        #[cfg(feature = "test-clock")]
        if let Some(clock) = PROCESS_CLOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            return Self::Injected(clock);
        }
        Self::Database
    }

    /// The statement, with the `;` that joins it to the transaction's opening, that makes the functions of a call
    /// read the injected time; empty when the clock is the database's.
    pub(crate) fn opening(&self) -> String {
        match self {
            Self::Database => String::new(),
            #[cfg(feature = "test-clock")]
            Self::Injected(clock) => format!(
                "; SELECT set_config('ostrel.test_now', '{}', true)",
                clock.now().unix_micros()
            ),
        }
    }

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
