//! The node's clock: the local time and the offset that turns it into Backend time.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ostrel_backend::{Backend, BackendError, Clock};
pub use ostrel_backend::{instant_after, system_time, wait_on};
use ostrel_gateway_proto::identifiers::Ts;
use tokio::time::Instant;

/// Whether this build of the crate has `test-clock` on, which a shipped binary never has.
pub const COMPILED_WITH_TEST_CLOCK: bool = cfg!(feature = "test-clock");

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
    #[cfg(feature = "test-clock")]
    refreshes: Arc<forced_refresh::Refreshes>,
}

impl NodeClock {
    /// Reads Backend time once and keeps the offset it implies.
    pub async fn sync(local: Arc<dyn Clock>, backend: &dyn Backend) -> Result<Self, BackendError> {
        Self::start(
            local,
            backend,
            #[cfg(feature = "test-clock")]
            Arc::clone(forced_refresh::Refreshes::process()),
        )
        .await
    }

    /// A clock that takes its forced refreshes, its offset floor and its installed local clock from `refreshes`
    /// instead of from the process's, so that a test owns the whole of what it forces.
    #[cfg(all(test, feature = "test-clock"))]
    pub(crate) async fn sync_with(
        refreshes: Arc<forced_refresh::Refreshes>,
        local: Arc<dyn Clock>,
        backend: &dyn Backend,
    ) -> Result<Self, BackendError> {
        Self::start(local, backend, refreshes).await
    }

    async fn start(
        local: Arc<dyn Clock>,
        backend: &dyn Backend,
        #[cfg(feature = "test-clock")] refreshes: Arc<forced_refresh::Refreshes>,
    ) -> Result<Self, BackendError> {
        #[cfg(feature = "test-clock")]
        let local = refreshes.installed_local_clock().unwrap_or(local);
        let backend_now = backend.now().await?;
        let offset = offset(backend_now, local.now());
        Ok(Self {
            local,
            offset_micros: Mutex::new(offset),
            #[cfg(feature = "test-clock")]
            refreshes,
        })
    }

    /// The node's local time.
    pub fn local_now(&self) -> Ts {
        self.local.now()
    }

    /// The node's local time as the outside world's wall clock reads it.
    pub fn local_wall_now(&self) -> Ts {
        self.local.wall_now()
    }

    /// The clock the node's local time is read from, and the node's waits are made on, shared.
    pub fn local_shared(&self) -> Arc<dyn Clock> {
        Arc::clone(&self.local)
    }

    /// The clock the node's local time is read from, and the node's waits are made on.
    pub fn local(&self) -> &dyn Clock {
        &*self.local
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
        let follower = Follower::join(self);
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
        self.at_least_the_floor(read)
    }
}

impl NodeClock {
    #[cfg(not(feature = "test-clock"))]
    #[expect(
        clippy::unused_self,
        reason = "only a build with `test-clock` has a floor"
    )]
    fn at_least_the_floor(&self, offset_micros: i64) -> i64 {
        offset_micros
    }

    #[cfg(feature = "test-clock")]
    fn at_least_the_floor(&self, offset_micros: i64) -> i64 {
        offset_micros.max(self.refreshes.offset_floor())
    }
}

/// What a refresh answers: the request it covers, which only a build with `test-clock` ever makes.
type Requested = u64;

#[cfg(not(feature = "test-clock"))]
struct Follower;

#[cfg(not(feature = "test-clock"))]
#[expect(
    clippy::unused_self,
    clippy::unused_async,
    reason = "the stand-in has the signatures of the follower a build with `test-clock` uses"
)]
impl Follower {
    fn join(_clock: &NodeClock) -> Self {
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
        _ = ticks.tick() => follower.requested_so_far(),
        asked_for = follower.wait_for_request_beyond() => asked_for,
    }
}

/// A process that forces its node clocks to read Backend time at once, and can tell when they have. The
/// end-to-end harness's own node binary uses it to make a move of its manual clock reach the offset of the
/// node before the scenario that moved it goes on; `ostrel serve` never calls it.
///
/// The state lives in a [`Refreshes`](forced_refresh::Refreshes). Every clock of a process shares the
/// process's one, which the free functions of this module drive; a test that forces refreshes builds its own,
/// so that no other test of its binary can cross it.
#[cfg(feature = "test-clock")]
pub mod forced_refresh {
    use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, Condvar, LazyLock, Mutex, PoisonError};

    use std::time::Duration;

    use tokio::sync::Notify;

    use ostrel_backend::Clock;

    use super::{NodeClock, Requested};

    /// How long a clock waits after a read that failed before it reads again for the request still outstanding.
    const FAILED_READ_DELAY: Duration = Duration::from_secs(1);

    /// The requests made to the node clocks that share it, and the floor under their offsets.
    pub struct Refreshes {
        requested: AtomicU64,
        wake: Notify,
        followers: Mutex<Vec<Arc<AtomicU64>>>,
        gate: Mutex<()>,
        covered: Condvar,
        offset_floor: AtomicI64,
        local_clock: Mutex<Option<Arc<dyn Clock>>>,
        parked: AtomicUsize,
    }

    static PROCESS: LazyLock<Arc<Refreshes>> = LazyLock::new(|| Arc::new(Refreshes::new()));

    impl Refreshes {
        pub(crate) fn new() -> Self {
            Self {
                requested: AtomicU64::new(0),
                wake: Notify::const_new(),
                followers: Mutex::new(Vec::new()),
                gate: Mutex::new(()),
                covered: Condvar::new(),
                offset_floor: AtomicI64::new(i64::MIN),
                local_clock: Mutex::new(None),
                parked: AtomicUsize::new(0),
            }
        }

        /// What every node clock of this process shares.
        pub(super) fn process() -> &'static Arc<Self> {
            &PROCESS
        }

        /// Makes every node clock of this set read Backend time at least `offset_micros` ahead of its local
        /// time from this call on, whatever offset it last read. The floor is never lowered.
        pub fn raise_offset_floor(&self, offset_micros: i64) {
            self.offset_floor.fetch_max(offset_micros, Ordering::SeqCst);
        }

        /// Makes every node clock of this set that starts from this call on read `clock` as its local clock,
        /// whatever clock it is given. The end-to-end node binary installs the clock its scenario moves, so
        /// that the node's time stands still between the advances of the scenario.
        pub fn install_local_clock(&self, clock: Arc<dyn Clock>) {
            *self
                .local_clock
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(clock);
        }

        pub(super) fn installed_local_clock(&self) -> Option<Arc<dyn Clock>> {
            self.local_clock
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }

        pub(super) fn offset_floor(&self) -> i64 {
            self.offset_floor.load(Ordering::SeqCst)
        }

        /// Asks every node clock of this set to read Backend time now. The answer is the number of the
        /// request, which [`refreshed`](Self::refreshed) reaches once every clock has taken a read that
        /// began after it.
        pub fn request(&self) -> u64 {
            let number = self.requested.fetch_add(1, Ordering::SeqCst) + 1;
            self.wake.notify_waiters();
            number
        }

        /// The number of the last request that a successful read of every node clock covered; zero while no
        /// clock follows Backend time.
        pub fn refreshed(&self) -> u64 {
            self.followers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .map(|covered| covered.load(Ordering::SeqCst))
                .min()
                .unwrap_or(0)
        }

        /// Blocks the calling thread until [`refreshed`](Self::refreshed) reaches `request`; a clock that covers
        /// a request says so, and the wait ends then. The thread counts as [waiting](Self::waiting) from the moment
        /// it holds the gate with the request uncovered until it wakes, and the gate is released only by the wait
        /// itself, so a reader that sees it waiting and then takes the gate sees it parked.
        pub fn wait_refreshed(&self, request: u64) {
            let mut gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
            while self.refreshed() < request {
                self.parked.fetch_add(1, Ordering::SeqCst);
                gate = self
                    .covered
                    .wait(gate)
                    .unwrap_or_else(PoisonError::into_inner);
                self.parked.fetch_sub(1, Ordering::SeqCst);
            }
        }

        /// How many threads are parked in [`wait_refreshed`](Self::wait_refreshed) now.
        pub fn waiting(&self) -> usize {
            self.parked.load(Ordering::SeqCst)
        }

        /// Tells the threads that wait for a refresh that what is covered changed. The gate is taken first, so
        /// that a thread between its look at what is covered and its wait cannot miss it.
        fn covered_changed(&self) {
            drop(self.gate.lock().unwrap_or_else(PoisonError::into_inner));
            self.covered.notify_all();
        }

        pub(super) fn requested_so_far(&self) -> Requested {
            self.requested.load(Ordering::SeqCst)
        }

        /// Waits for a request after the last one a clock covered, whether it was made before or while it
        /// waits.
        pub(super) async fn wait_for_request_beyond(&self, covered: Requested) -> Requested {
            loop {
                let woken = self.wake.notified();
                tokio::pin!(woken);
                woken.as_mut().enable();
                let asked_for = self.requested_so_far();
                if asked_for > covered {
                    return asked_for;
                }
                woken.await;
            }
        }
    }

    /// Makes every node clock of this process read Backend time at least `offset_micros` ahead of its local
    /// time from this call on, whatever offset it last read. A process that is about to move the time its
    /// scripts hand the Backend raises the floor first, so that no instant a node computes itself (the queue
    /// expiry of a dispatch, the deadline of a call) is in the time before the move while the Backend already
    /// compares it against the time after. The floor is never lowered.
    pub fn raise_offset_floor(offset_micros: i64) {
        PROCESS.raise_offset_floor(offset_micros);
    }

    /// Makes every node clock of this process that starts from this call on read `clock` as its local clock.
    pub fn install_local_clock(clock: Arc<dyn Clock>) {
        PROCESS.install_local_clock(clock);
    }

    /// Asks every node clock of this process to read Backend time now.
    pub fn request() -> u64 {
        PROCESS.request()
    }

    /// The number of the last request that a successful read of every node clock of this process covered.
    pub fn refreshed() -> u64 {
        PROCESS.refreshed()
    }

    /// Blocks the calling thread until every node clock of this process covered request number `request`.
    pub fn wait_refreshed(request: u64) {
        PROCESS.wait_refreshed(request);
    }

    /// A node clock that follows Backend time, with the last request a read of its own covered.
    pub(super) struct Follower {
        refreshes: Arc<Refreshes>,
        covered: Arc<AtomicU64>,
    }

    impl Follower {
        pub(super) fn join(clock: &NodeClock) -> Self {
            let covered = Arc::new(AtomicU64::new(0));
            let refreshes = Arc::clone(&clock.refreshes);
            refreshes
                .followers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(Arc::clone(&covered));
            Self { refreshes, covered }
        }

        pub(super) fn covered(&self) -> Requested {
            self.covered.load(Ordering::SeqCst)
        }

        pub(super) fn requested_so_far(&self) -> Requested {
            self.refreshes.requested_so_far()
        }

        pub(super) async fn wait_for_request_beyond(&self) -> Requested {
            self.refreshes.wait_for_request_beyond(self.covered()).await
        }

        pub(super) fn acknowledge(&self, asked_for: Requested) {
            self.covered.fetch_max(asked_for, Ordering::SeqCst);
            self.refreshes.covered_changed();
        }

        pub(super) async fn pause_after_failure(&self) {
            tokio::time::sleep(FAILED_READ_DELAY).await;
        }
    }

    impl Drop for Follower {
        fn drop(&mut self) {
            self.refreshes
                .followers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retain(|other| !Arc::ptr_eq(other, &self.covered));
            self.refreshes.covered_changed();
        }
    }
}

/// The offset between Backend time and the node's local time, in microseconds. Both instants are not
/// before the Unix epoch, so their difference always fits.
fn offset(backend_now: Ts, local_now: Ts) -> i64 {
    backend_now.unix_micros() - local_now.unix_micros()
}

#[cfg(test)]
#[path = "node_clock_test.rs"]
mod node_clock_test;
