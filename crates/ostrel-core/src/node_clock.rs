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
        let follower = Follower::join();
        loop {
            let asked_for = next_refresh(&mut ticks, &follower).await;
            match self.refresh(backend).await {
                Ok(()) => follower.acknowledge(asked_for),
                Err(error) => {
                    tracing::warn!(%error, "backend time could not be read; keeping the previous offset");
                    follower.pause_after_failure().await;
                }
            }
        }
    }

    fn offset(&self) -> i64 {
        let read = *self
            .offset_micros
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        at_least_the_floor(read)
    }
}

#[cfg(not(feature = "test-clock"))]
fn at_least_the_floor(offset_micros: i64) -> i64 {
    offset_micros
}

#[cfg(feature = "test-clock")]
fn at_least_the_floor(offset_micros: i64) -> i64 {
    offset_micros.max(forced_refresh::offset_floor())
}

/// What a refresh answers: the request it covers, which only a build with `test-clock` ever makes.
type Requested = u64;

#[cfg(not(feature = "test-clock"))]
struct Follower;

#[cfg(not(feature = "test-clock"))]
impl Follower {
    fn join() -> Self {
        Self
    }

    fn acknowledge(&self, _asked_for: Requested) {}

    async fn pause_after_failure(&self) {}
}

#[cfg(not(feature = "test-clock"))]
async fn next_refresh(ticks: &mut tokio::time::Interval, _follower: &Follower) -> Requested {
    ticks.tick().await;
    0
}

#[cfg(feature = "test-clock")]
use forced_refresh::Follower;

#[cfg(feature = "test-clock")]
async fn next_refresh(ticks: &mut tokio::time::Interval, follower: &Follower) -> Requested {
    tokio::select! {
        _ = ticks.tick() => forced_refresh::requested_so_far(),
        asked_for = forced_refresh::wait_for_request_beyond(follower.covered()) => asked_for,
    }
}

/// A process that forces its node clocks to read Backend time at once, and can tell when they have. The
/// end-to-end harness's own node binary uses it to make a move of its manual clock reach the offset of the
/// node before the scenario that moved it goes on; `ostrel serve` never calls it.
#[cfg(feature = "test-clock")]
pub mod forced_refresh {
    use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};

    use std::time::Duration;

    use tokio::sync::Notify;

    use super::Requested;

    /// How long a clock waits after a read that failed before it reads again for the request still outstanding.
    const FAILED_READ_DELAY: Duration = Duration::from_secs(1);

    static REQUESTED: AtomicU64 = AtomicU64::new(0);
    static WAKE: Notify = Notify::const_new();
    static FOLLOWERS: Mutex<Vec<Arc<AtomicU64>>> = Mutex::new(Vec::new());
    static OFFSET_FLOOR: AtomicI64 = AtomicI64::new(i64::MIN);

    /// Makes every node clock of this process read Backend time at least `offset_micros` ahead of its local
    /// time from this call on, whatever offset it last read. A process that is about to move the time its
    /// scripts hand the Backend raises the floor first, so that no instant a node computes itself (the queue
    /// expiry of a dispatch, the deadline of a call) is in the time before the move while the Backend already
    /// compares it against the time after. The floor is never lowered.
    pub fn raise_offset_floor(offset_micros: i64) {
        OFFSET_FLOOR.fetch_max(offset_micros, Ordering::SeqCst);
    }

    pub(super) fn offset_floor() -> i64 {
        OFFSET_FLOOR.load(Ordering::SeqCst)
    }

    /// A node clock that follows Backend time, with the last request a read of its own covered.
    pub(super) struct Follower {
        covered: Arc<AtomicU64>,
    }

    impl Follower {
        pub(super) fn join() -> Self {
            let covered = Arc::new(AtomicU64::new(0));
            FOLLOWERS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(Arc::clone(&covered));
            Self { covered }
        }

        pub(super) fn covered(&self) -> Requested {
            self.covered.load(Ordering::SeqCst)
        }

        pub(super) fn acknowledge(&self, asked_for: Requested) {
            self.covered.fetch_max(asked_for, Ordering::SeqCst);
        }

        pub(super) async fn pause_after_failure(&self) {
            tokio::time::sleep(FAILED_READ_DELAY).await;
        }
    }

    impl Drop for Follower {
        fn drop(&mut self) {
            FOLLOWERS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retain(|other| !Arc::ptr_eq(other, &self.covered));
        }
    }

    /// Asks every node clock of this process to read Backend time now. The answer is the number of the
    /// request, which [`refreshed`] reaches once every clock has taken a read that began after it.
    pub fn request() -> u64 {
        let number = REQUESTED.fetch_add(1, Ordering::SeqCst) + 1;
        WAKE.notify_waiters();
        number
    }

    /// The number of the last request that a successful read of every node clock covered; zero while no clock
    /// follows Backend time.
    pub fn refreshed() -> u64 {
        FOLLOWERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|covered| covered.load(Ordering::SeqCst))
            .min()
            .unwrap_or(0)
    }

    pub(super) fn requested_so_far() -> Requested {
        REQUESTED.load(Ordering::SeqCst)
    }

    /// Waits for a request after the last one a clock covered, whether it was made before or while it waits.
    pub(super) async fn wait_for_request_beyond(covered: Requested) -> Requested {
        loop {
            let woken = WAKE.notified();
            tokio::pin!(woken);
            woken.as_mut().enable();
            let asked_for = requested_so_far();
            if asked_for > covered {
                return asked_for;
            }
            woken.await;
        }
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
