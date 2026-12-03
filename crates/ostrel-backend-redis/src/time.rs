#[cfg(feature = "test-clock")]
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use ostrel_backend::BackendError;
#[cfg(feature = "test-clock")]
use ostrel_backend::Clock;
use ostrel_proto::identifiers::Ts;

use crate::error::RedisBackendError;

/// Where scripts take Backend time from. Every script starts with the source's prelude, which defines
/// `backend_now()` in microseconds.
pub(crate) enum TimeSource {
    /// Redis `TIME`, never a node's clock, so all nodes compare against one time.
    Redis,
    /// The conformance suite's clock, passed by the node as each script's last argument.
    #[cfg(feature = "test-clock")]
    Injected(Arc<dyn Clock>),
}

impl TimeSource {
    pub(crate) fn prelude(&self) -> &'static str {
        match self {
            Self::Redis => include_str!("scripts/time_redis.lua"),
            #[cfg(feature = "test-clock")]
            Self::Injected(_) => include_str!("scripts/time_injected.lua"),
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
