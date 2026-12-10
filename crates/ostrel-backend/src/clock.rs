use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{LazyLock, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ostrel_proto::identifiers::Ts;

/// A wait for an instant of a clock, handed out by [`Clock::sleep_until`].
pub type Sleep<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// The source of time: of Backend time for adapters that have no clock of their own, and of every duration a
/// node waits on or compares against.
pub trait Clock: Send + Sync {
    fn now(&self) -> Ts;

    /// The time of the outside world's wall clock, for what is compared with times that clock made (a token's
    /// expiry, a CEL `now`). A clock that does not follow a host's wall clock reads the same as [`Clock::now`].
    fn wall_now(&self) -> Ts {
        self.now()
    }

    /// The time since an arbitrary origin, on a reading that never steps: only what is measured as a span
    /// between two readings of it (how long ago something happened) may use it, never a comparison with a time
    /// from elsewhere. A clock that only moves when it is moved reads its own time.
    fn monotonic_now(&self) -> Duration {
        Duration::from_micros(u64::try_from(self.now().unix_micros()).unwrap_or(0))
    }

    /// Completes once this clock reads `until` or later, and at once when it already does.
    fn sleep_until(&self, until: Ts) -> Sleep<'_>;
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

/// Waits on `clock` for `after` from its reading now, which on a clock that stands still ends when the clock
/// is moved there. A wait that would end past the largest time there is never ends.
pub async fn wait_on(clock: &dyn Clock, after: Duration) {
    match instant_after(clock.now(), after) {
        Some(until) => clock.sleep_until(until).await,
        None => std::future::pending().await,
    }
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

/// Backend time read from the host's system clock.
///
/// Its [`Clock::sleep_until`] for an instant ahead needs a tokio runtime with its timer enabled and panics when
/// there is none.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
enum SystemClockError {
    #[error("system time is before the Unix epoch")]
    BeforeUnixEpoch,
    #[error("system time is beyond the largest backend time")]
    BeyondLargestTime,
}

/// The two readings a system clock is made of.
trait TimeSources: Send + Sync {
    fn wall(&self) -> SystemTime;
    /// The time since an arbitrary origin, on a clock that never steps.
    fn monotonic(&self) -> Duration;
}

struct HostSources {
    origin: Instant,
}

impl TimeSources for HostSources {
    fn wall(&self) -> SystemTime {
        SystemTime::now()
    }

    fn monotonic(&self) -> Duration {
        self.origin.elapsed()
    }
}

/// Backend time that never runs slower than the monotonic clock: a reading is the later of the wall clock and
/// the previous reading plus the monotonic time since it. A wall clock stepped back cannot lengthen a wait or
/// a budget; one stepped forward is followed. A caller samples the sources before it takes the lock, so a
/// sample can be stored after a later one: the stored monotonic time never goes back, or the next reading
/// would count the span between the two samples twice.
struct TrackedClock<S> {
    sources: S,
    last: Mutex<Option<Reading>>,
}

#[derive(Debug, Clone, Copy)]
struct Reading {
    time: Ts,
    monotonic: Duration,
}

impl<S: TimeSources> TrackedClock<S> {
    fn new(sources: S) -> Self {
        Self {
            sources,
            last: Mutex::new(None),
        }
    }

    #[expect(
        clippy::expect_used,
        reason = "a host clock outside 1970 to year 294247 is a broken host, not a recoverable condition"
    )]
    fn read(&self) -> Ts {
        let wall = ts_from_system_time(self.sources.wall())
            .expect("system time is within the backend time range");
        let monotonic = self.sources.monotonic();
        let mut last = self
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let time = match *last {
            Some(previous) => wall.max(previous.advanced_to(monotonic)),
            None => wall,
        };
        let monotonic = last.map_or(monotonic, |previous| previous.monotonic.max(monotonic));
        *last = Some(Reading { time, monotonic });
        time
    }

    /// The wall clock as it is, never held up by the floor of the readings and never moving it.
    #[expect(
        clippy::expect_used,
        reason = "a host clock outside 1970 to year 294247 is a broken host, not a recoverable condition"
    )]
    fn wall(&self) -> Ts {
        ts_from_system_time(self.sources.wall())
            .expect("system time is within the backend time range")
    }

    fn monotonic(&self) -> Duration {
        Duration::from_micros(u64::try_from(self.read().unix_micros()).unwrap_or(0))
    }

    fn sleep_until(&self, until: Ts) -> Sleep<'_> {
        let remaining = until
            .unix_micros()
            .saturating_sub(self.read().unix_micros());
        match u64::try_from(remaining) {
            Ok(micros) if micros > 0 => Box::pin(tokio::time::sleep(Duration::from_micros(micros))),
            _ => Box::pin(std::future::ready(())),
        }
    }
}

impl Reading {
    /// This reading moved on by the monotonic time since it, held at the largest backend time.
    fn advanced_to(self, monotonic: Duration) -> Ts {
        let passed =
            i64::try_from(monotonic.saturating_sub(self.monotonic).as_micros()).unwrap_or(i64::MAX);
        Ts::try_from(self.time.unix_micros().saturating_add(passed)).unwrap_or(self.time)
    }
}

static HOST: LazyLock<TrackedClock<HostSources>> = LazyLock::new(|| {
    TrackedClock::new(HostSources {
        origin: Instant::now(),
    })
});

impl Clock for SystemClock {
    fn now(&self) -> Ts {
        HOST.read()
    }

    fn wall_now(&self) -> Ts {
        HOST.wall()
    }

    fn monotonic_now(&self) -> Duration {
        HOST.monotonic()
    }

    /// Sleeps on the runtime's timer for the span from now to `until`, once: a runtime whose timer is paused
    /// must be able to finish the sleep without the system clock moving.
    fn sleep_until(&self, until: Ts) -> Sleep<'_> {
        HOST.sleep_until(until)
    }
}

/// Truncates to whole microseconds, the resolution of backend time.
fn ts_from_system_time(time: SystemTime) -> Result<Ts, SystemClockError> {
    let since_epoch = time
        .duration_since(UNIX_EPOCH)
        .map_err(|_before_epoch| SystemClockError::BeforeUnixEpoch)?;
    i64::try_from(since_epoch.as_micros())
        .ok()
        .and_then(|unix_micros| Ts::try_from(unix_micros).ok())
        .ok_or(SystemClockError::BeyondLargestTime)
}

/// A clock that only tests move, and only forward, so Backend time stays non-decreasing.
#[derive(Debug)]
pub struct ManualClock {
    state: Mutex<ManualState>,
}

#[derive(Debug)]
struct ManualState {
    now: Ts,
    next_sleeper: u64,
    sleepers: BTreeMap<(Ts, u64), Waker>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ManualClockError {
    #[error("cannot move the clock back from {current} µs to {requested} µs")]
    Backwards { current: Ts, requested: Ts },
    #[error("advancing {current} µs by {by:?} passes the largest backend time")]
    Overflow { current: Ts, by: Duration },
    #[error("cannot advance by {by:?}: backend time has whole microseconds only")]
    NotWholeMicroseconds { by: Duration },
}

impl ManualClock {
    pub fn new(start: Ts) -> Self {
        Self {
            state: Mutex::new(ManualState {
                now: start,
                next_sleeper: 0,
                sleepers: BTreeMap::new(),
            }),
        }
    }

    /// Moves the clock forward by `by` and returns the new time.
    pub fn advance(&self, by: Duration) -> Result<Ts, ManualClockError> {
        if !by.subsec_nanos().is_multiple_of(1_000) {
            return Err(ManualClockError::NotWholeMicroseconds { by });
        }
        let mut state = self.lock();
        let current = state.now;
        let advanced = i64::try_from(by.as_micros())
            .ok()
            .and_then(|micros| current.unix_micros().checked_add(micros))
            .and_then(|unix_micros| Ts::try_from(unix_micros).ok())
            .ok_or(ManualClockError::Overflow { current, by })?;
        let due = state.move_to(advanced);
        drop(state);
        wake_all(due);
        Ok(advanced)
    }

    /// How many polled sleepers wait on this clock to be moved.
    pub fn sleepers(&self) -> usize {
        self.lock().sleepers.len()
    }

    /// Moves the clock to `to`, which must not be earlier than the current time.
    pub fn set(&self, to: Ts) -> Result<(), ManualClockError> {
        let mut state = self.lock();
        if to < state.now {
            return Err(ManualClockError::Backwards {
                current: state.now,
                requested: to,
            });
        }
        let due = state.move_to(to);
        drop(state);
        wake_all(due);
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ManualState> {
        // The state is replaced in whole steps, so a panic elsewhere while the lock was held cannot leave it
        // half-written.
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl ManualState {
    /// Sets the time and takes out the wakers of the sleepers it reached, in the order of their instants.
    fn move_to(&mut self, to: Ts) -> Vec<Waker> {
        self.now = to;
        // An id is never `u64::MAX`, so the split keeps exactly the sleepers whose instant is after `to`.
        let still_waiting = self.sleepers.split_off(&(to, u64::MAX));
        let reached = std::mem::replace(&mut self.sleepers, still_waiting);
        reached.into_values().collect()
    }
}

fn wake_all(wakers: Vec<Waker>) {
    for waker in wakers {
        waker.wake();
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Ts {
        self.lock().now
    }

    fn sleep_until(&self, until: Ts) -> Sleep<'_> {
        let mut state = self.lock();
        let id = state.next_sleeper;
        state.next_sleeper += 1;
        drop(state);
        Box::pin(ManualSleep {
            clock: self,
            until,
            id,
        })
    }
}

struct ManualSleep<'a> {
    clock: &'a ManualClock,
    until: Ts,
    id: u64,
}

impl Future for ManualSleep<'_> {
    type Output = ();

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        let mut state = self.clock.lock();
        if state.now >= self.until {
            return Poll::Ready(());
        }
        state
            .sleepers
            .insert((self.until, self.id), context.waker().clone());
        Poll::Pending
    }
}

impl Drop for ManualSleep<'_> {
    fn drop(&mut self) {
        self.clock.lock().sleepers.remove(&(self.until, self.id));
    }
}

#[cfg(test)]
#[path = "clock_test.rs"]
mod clock_test;
