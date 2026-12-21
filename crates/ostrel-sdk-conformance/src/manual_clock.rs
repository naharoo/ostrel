//! The clock a driver fills the time seam of an SDK with: it stands still until it is advanced, says which timers
//! are asleep, and counts, per timer name, the waits that began and ended.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, SystemTime};

use ostrel_sdk::{Moment, Sleep, Time, TimeSource, Wait};
use tokio::sync::Notify;

/// What a clock counts about its timers, by timer name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Waits {
    pub asleep: BTreeMap<String, u64>,
    pub began: BTreeMap<String, u64>,
    pub ended: BTreeMap<String, u64>,
}

/// The wall time a clock starts at, 2030-01-01T00:00:00Z, so a scenario names the deadlines it sends.
const WALL_START: Duration = Duration::from_hours(525_960);

struct Sleeper {
    id: u64,
    until: Moment,
    wait: Wait,
    waker: Waker,
}

#[derive(Default)]
struct State {
    elapsed: Duration,
    next_id: u64,
    asleep: Vec<Sleeper>,
    began: BTreeMap<String, u64>,
    ended: BTreeMap<String, u64>,
    polled_since_advance: BTreeMap<String, u64>,
    woken: BTreeSet<u64>,
}

struct Shared {
    state: Mutex<State>,
    changed: Notify,
}

/// A manual clock.
#[derive(Clone)]
pub struct ManualClock {
    shared: Arc<Shared>,
}

impl Default for ManualClock {
    fn default() -> Self {
        Self::new()
    }
}

fn count(counts: &mut BTreeMap<String, u64>, wait: Wait) {
    *counts.entry(wait.as_str().to_owned()).or_default() += 1;
}

impl ManualClock {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State::default()),
                changed: Notify::new(),
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The handle an SDK reads this clock through.
    pub fn time(&self) -> Time {
        Time::new(self.clone())
    }

    /// The time the clock has been advanced by in all.
    pub fn elapsed(&self) -> Duration {
        self.state().elapsed
    }

    /// Moves the clock ahead by `by` and wakes every timer it reaches. What it returns says which timers were
    /// woken, and [`Advanced::ran`] waits until each has ended or been dropped.
    pub fn advance(&self, by: Duration) -> Advanced {
        let (due, woken): (Vec<Waker>, BTreeSet<u64>) = {
            let mut state = self.state();
            state.elapsed = state.elapsed.saturating_add(by);
            state.polled_since_advance.clear();
            let now = Moment::after_start(state.elapsed);
            let (reached, later): (Vec<_>, Vec<_>) = std::mem::take(&mut state.asleep)
                .into_iter()
                .partition(|sleeper| sleeper.until <= now);
            state.asleep = later;
            let woken: BTreeSet<u64> = reached.iter().map(|sleeper| sleeper.id).collect();
            state.woken.extend(&woken);
            (
                reached.into_iter().map(|sleeper| sleeper.waker).collect(),
                woken,
            )
        };
        self.shared.changed.notify_waiters();
        due.into_iter().for_each(Waker::wake);
        Advanced {
            clock: self.clone(),
            woken,
        }
    }

    pub fn waits(&self) -> Waits {
        let state = self.state();
        let mut asleep = BTreeMap::new();
        for sleeper in &state.asleep {
            count(&mut asleep, sleeper.wait);
        }
        Waits {
            asleep,
            began: state.began.clone(),
            ended: state.ended.clone(),
        }
    }

    fn is_settled(&self, wait: &str, wanted: u64) -> bool {
        let state = self.state();
        let asleep = state
            .asleep
            .iter()
            .filter(|sleeper| sleeper.wait.as_str() == wait)
            .count();
        let asleep = u64::try_from(asleep).unwrap_or(u64::MAX);
        let polled = state.polled_since_advance.get(wait).copied().unwrap_or(0);
        asleep >= wanted || (polled >= wanted && asleep == 0)
    }

    /// Completes once at least `count` timers named `wait` are asleep, however long ago each began, or `count` began
    /// since the last advance and none is asleep, which is what a wait of no time looks like.
    pub async fn settled(&self, wait: &str, count: u64) {
        loop {
            let changed = self.shared.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.is_settled(wait, count) {
                return;
            }
            changed.await;
        }
    }

    /// Completes once `count` timers named `wait` have begun in all, whether they are asleep, ended or dropped.
    pub async fn begun(&self, wait: &str, count: u64) {
        loop {
            let changed = self.shared.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.state().began.get(wait).copied().unwrap_or(0) >= count {
                return;
            }
            changed.await;
        }
    }
}

/// An advance of the clock, whose woken timers may not have run yet.
#[derive(Debug)]
pub struct Advanced {
    clock: ManualClock,
    woken: BTreeSet<u64>,
}

impl std::fmt::Debug for ManualClock {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ManualClock")
    }
}

impl Advanced {
    /// Completes once every timer this advance woke has been polled to its end, and so counted as ended, or has
    /// been dropped. What the SDK does after its timer ended is not waited for: a scenario orders it by reading
    /// what the SDK writes.
    pub async fn ran(self) {
        loop {
            let changed = self.clock.shared.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.clock.state().woken.is_disjoint(&self.woken) {
                return;
            }
            changed.await;
        }
    }
}

impl TimeSource for ManualClock {
    fn now(&self) -> Moment {
        Moment::after_start(self.elapsed())
    }

    fn wall(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH + WALL_START + self.elapsed()
    }

    fn sleep_until(&self, wait: Wait, until: Moment) -> Sleep {
        {
            let mut state = self.state();
            count(&mut state.began, wait);
        }
        Box::pin(Sleeping {
            clock: self.clone(),
            until,
            wait,
            id: None,
            polled: false,
        })
    }
}

struct Sleeping {
    clock: ManualClock,
    until: Moment,
    wait: Wait,
    id: Option<u64>,
    polled: bool,
}

impl Future for Sleeping {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        let first_poll = !std::mem::replace(&mut self.polled, true);
        let mut state = self.clock.state();
        if first_poll {
            count(&mut state.polled_since_advance, self.wait);
        }
        if let Some(id) = self.id {
            state.asleep.retain(|sleeper| sleeper.id != id);
            state.woken.remove(&id);
        }
        if Moment::after_start(state.elapsed) >= self.until {
            count(&mut state.ended, self.wait);
            drop(state);
            self.id = None;
            self.clock.shared.changed.notify_waiters();
            return Poll::Ready(());
        }
        let id = state.next_id;
        state.next_id += 1;
        state.asleep.push(Sleeper {
            id,
            until: self.until,
            wait: self.wait,
            waker: context.waker().clone(),
        });
        drop(state);
        self.id = Some(id);
        self.clock.shared.changed.notify_waiters();
        Poll::Pending
    }
}

impl Drop for Sleeping {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            let mut state = self.clock.state();
            state.asleep.retain(|sleeper| sleeper.id != id);
            state.woken.remove(&id);
            drop(state);
            self.clock.shared.changed.notify_waiters();
        }
    }
}

#[cfg(test)]
#[path = "manual_clock_test.rs"]
mod manual_clock_test;
