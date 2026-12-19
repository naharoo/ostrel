use std::sync::atomic::{AtomicI64, Ordering};
#[cfg(feature = "test-clock")]
use std::sync::{Arc, Mutex, PoisonError};

use ostrel_backend::BackendError;
#[cfg(feature = "test-clock")]
use ostrel_backend::Clock;
use ostrel_gateway_proto::identifiers::Ts;

use crate::error::RedisBackendError;
use crate::keys::KeyPrefix;

/// Where scripts take Backend time from. Every script starts with the source's prelude, which defines
/// `backend_now()` in microseconds.
pub(crate) enum TimeSource {
    /// Redis `TIME`, never a node's clock, so all nodes compare against one time.
    Redis,
    /// The conformance suite's clock, passed by the node as each script's last argument. A script runs at the
    /// latest time any script of its key prefix was given, so several clocks on one Redis never take time back.
    #[cfg(feature = "test-clock")]
    Injected(Arc<dyn Clock>),
}

/// The key, under the prefix, of the latest time a script was given by an injected clock.
#[cfg(feature = "test-clock")]
pub(crate) const INJECTED_TIME_KEY: &str = "time:injected";

/// The clock a binary installed for its process, which every connection made after reads instead of Redis `TIME`.
#[cfg(feature = "test-clock")]
static PROCESS_CLOCK: Mutex<Option<Arc<dyn Clock>>> = Mutex::new(None);

/// Makes every `RedisBackend::connect` after this call read `clock` instead of Redis `TIME`, as a binary built
/// for the end-to-end suite does at its start. A clock installed earlier is replaced.
#[cfg(feature = "test-clock")]
pub fn install_process_clock(clock: Arc<dyn Clock>) {
    *PROCESS_CLOCK.lock().unwrap_or_else(PoisonError::into_inner) = Some(clock);
}

/// Makes `RedisBackend::connect` read Redis `TIME` again.
#[cfg(feature = "test-clock")]
pub fn remove_process_clock() {
    *PROCESS_CLOCK.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

impl TimeSource {
    /// The source a connection reads: the process clock when one was installed, Redis `TIME` otherwise.
    pub(crate) fn for_connection() -> Self {
        #[cfg(feature = "test-clock")]
        if let Some(clock) = PROCESS_CLOCK
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            return Self::Injected(clock);
        }
        Self::Redis
    }

    /// The prelude of a script under `prefix`. The injected one starts with the key that holds the latest time
    /// any script of the prefix was given.
    #[cfg_attr(
        not(feature = "test-clock"),
        expect(
            unused_variables,
            reason = "only the injected prelude, which the feature adds, names a key"
        )
    )]
    pub(crate) fn prelude(&self, prefix: &KeyPrefix) -> String {
        match self {
            Self::Redis => include_str!("scripts/time_redis.lua").to_owned(),
            #[cfg(feature = "test-clock")]
            Self::Injected(_) => format!(
                "local INJECTED_TIME_KEY = {}\n{}",
                crate::scripts::lua_string_literal(&format!("{prefix}{INJECTED_TIME_KEY}")),
                include_str!("scripts/time_injected.lua")
            ),
        }
    }

    /// The argument a node appends to every script invocation, if the source needs one.
    pub(crate) fn script_time_arg(&self) -> Option<String> {
        match self {
            Self::Redis => None,
            #[cfg(feature = "test-clock")]
            Self::Injected(clock) => Some(clock.now().unix_micros().to_string()),
        }
    }
}

/// Keeps the Backend time a node reports from going back when the Redis host clock steps back.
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

pub(crate) fn ts_from_reply(unix_micros: i64) -> Result<Ts, BackendError> {
    Ts::try_from(unix_micros)
        .map_err(|_before_epoch| RedisBackendError::TimeOutOfRange { unix_micros }.into())
}

#[cfg(test)]
#[path = "time_test.rs"]
mod time_test;
