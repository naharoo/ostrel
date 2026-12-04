//! The node's clock: the local time and the offset that turns it into Backend time.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use ostrel_backend::{Backend, BackendError, Clock};
use ostrel_proto::identifiers::Ts;
use tokio::time::Instant;

/// How often the node refreshes the offset between its local time and Backend time.
pub const BACKEND_TIME_REFRESH_INTERVAL: Duration = Duration::from_secs(10);

/// Backend time beyond the largest representable instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("backend time is beyond the largest representable instant")]
pub struct BackendTimeOutOfRange {
    pub local: Ts,
    pub offset_micros: i64,
}

/// The node's clock: its local time and the offset `backend_now - local_now` that it keeps fresh.
pub struct NodeClock {
    local: Arc<dyn Clock>,
    offset_micros: Mutex<i64>,
}

impl NodeClock {
    /// Reads Backend time once and keeps the offset it implies.
    pub async fn sync(local: Arc<dyn Clock>, backend: &dyn Backend) -> Result<Self, BackendError> {
        let backend_now = backend.now().await?;
        let offset = offset(backend_now, local.now());
        Ok(Self {
            local,
            offset_micros: Mutex::new(offset),
        })
    }

    /// The node's local time.
    pub fn local_now(&self) -> Ts {
        self.local.now()
    }

    /// Backend time as the node reads it: its local time plus the offset.
    pub fn backend_now(&self) -> Result<Ts, BackendTimeOutOfRange> {
        let local = self.local_now();
        let offset = self.offset();
        let backend_now = local
            .unix_micros()
            .checked_add(offset)
            .and_then(|micros| Ts::try_from(micros).ok())
            .ok_or(BackendTimeOutOfRange {
                local,
                offset_micros: offset,
            })?;
        Ok(backend_now)
    }

    /// Reads Backend time again and keeps the offset it implies; the previous offset stays when the read
    /// fails.
    pub async fn refresh(&self, backend: &dyn Backend) -> Result<(), BackendError> {
        let backend_now = backend.now().await?;
        let offset = offset(backend_now, self.local_now());
        *self
            .offset_micros
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = offset;
        Ok(())
    }

    /// Keeps the offset fresh until the returned future is dropped.
    pub async fn follow(&self, backend: &dyn Backend, interval: Duration) {
        let mut ticks = tokio::time::interval_at(Instant::now() + interval, interval);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            if let Err(error) = self.refresh(backend).await {
                tracing::warn!(%error, "backend time could not be read; keeping the previous offset");
            }
        }
    }

    fn offset(&self) -> i64 {
        *self
            .offset_micros
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// The instant `after` from `from`, counting whole microseconds; `None` when Backend time does not reach that
/// far. Every deadline, expiry and grace the core computes goes through it, so none of them can overflow
/// silently.
pub fn instant_after(from: Ts, after: Duration) -> Option<Ts> {
    i64::try_from(after.as_micros())
        .ok()
        .and_then(|micros| from.unix_micros().checked_add(micros))
        .and_then(|micros| Ts::try_from(micros).ok())
}

/// The offset between Backend time and the node's local time, in microseconds. Both instants are not
/// before the Unix epoch, so their difference always fits.
fn offset(backend_now: Ts, local_now: Ts) -> i64 {
    backend_now.unix_micros() - local_now.unix_micros()
}

/// The system time of an instant, for the rules that evaluate against a wall clock rather than Backend time.
#[expect(
    clippy::expect_used,
    reason = "Ts::try_from rejects an instant before the Unix epoch, so its micros are never negative"
)]
pub fn system_time(ts: Ts) -> SystemTime {
    let micros = u64::try_from(ts.unix_micros())
        .expect("a Ts is never before the Unix epoch, which its only constructor rejects");
    SystemTime::UNIX_EPOCH + Duration::from_micros(micros)
}

#[cfg(test)]
#[path = "node_clock_test.rs"]
mod node_clock_test;
