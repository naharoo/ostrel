//! A time source the unit tests of this crate move by hand: it stands still until a test advances it, and says
//! which timers are asleep, so a test orders its next move on a condition and never on a delay.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, SystemTime};

use tokio::sync::Notify;

use crate::time::{Moment, Sleep, Time, TimeSource, Wait};

/// The wall time a [`ManualTime`] starts at.
const WALL_START: Duration = Duration::from_hours(500_000);

struct Sleeper {
    id: u64,
    until: Moment,
    wait: Wait,
    waker: Waker,
}

#[derive(Default)]
struct State {
    now: Duration,
    next_id: u64,
    asleep: Vec<Sleeper>,
}

struct Shared {
    state: Mutex<State>,
    changed: Notify,
}

/// A manual clock and the handle to read it by.
#[derive(Clone)]
pub(crate) struct ManualTime {
    shared: Arc<Shared>,
}

impl ManualTime {
    pub(crate) fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State::default()),
                changed: Notify::new(),
            }),
        }
    }

    /// The handle every timer of a client reads this clock through.
    pub(crate) fn time(&self) -> Time {
        Time::new(self.clone())
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The reading now.
    pub(crate) fn moment(&self) -> Moment {
        Moment::after_start(self.state().now)
    }

    /// Moves the clock ahead by `by` and wakes every timer it reaches.
    pub(crate) fn advance(&self, by: Duration) {
        let due: Vec<Waker> = {
            let mut state = self.state();
            state.now = state.now.saturating_add(by);
            let now = Moment::after_start(state.now);
            let (reached, later): (Vec<_>, Vec<_>) = std::mem::take(&mut state.asleep)
                .into_iter()
                .partition(|sleeper| sleeper.until <= now);
            state.asleep = later;
            reached.into_iter().map(|sleeper| sleeper.waker).collect()
        };
        self.shared.changed.notify_waiters();
        due.into_iter().for_each(Waker::wake);
    }

    /// How many timers named `wait` are asleep: polled, registered, and not yet reached by the clock.
    pub(crate) fn asleep(&self, wait: Wait) -> usize {
        self.state()
            .asleep
            .iter()
            .filter(|sleeper| sleeper.wait == wait)
            .count()
    }

    /// The moments the timers named `wait` that are asleep end at, earliest first.
    pub(crate) fn due(&self, wait: Wait) -> Vec<Moment> {
        let mut due: Vec<Moment> = self
            .state()
            .asleep
            .iter()
            .filter(|sleeper| sleeper.wait == wait)
            .map(|sleeper| sleeper.until)
            .collect();
        due.sort();
        due
    }

    /// Completes once the timers named `wait` that are asleep are due exactly at `moments`, earliest first.
    pub(crate) async fn until_due(&self, wait: Wait, moments: &[Moment]) {
        loop {
            let changed = self.shared.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.due(wait) == moments {
                return;
            }
            changed.await;
        }
    }

    /// Completes once exactly `count` timers named `wait` are asleep.
    pub(crate) async fn until_asleep(&self, wait: Wait, count: usize) {
        loop {
            let changed = self.shared.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.asleep(wait) == count {
                return;
            }
            changed.await;
        }
    }
}

/// Polls `work` once, with a waker that wakes nothing: a test that moves the clock polls again itself.
pub(crate) fn poll_now<F: Future>(work: &mut Pin<&mut F>) -> Poll<F::Output> {
    work.as_mut().poll(&mut Context::from_waker(Waker::noop()))
}

impl ManualTime {
    /// Drives `work` until exactly `count` timers named `wait` are asleep, and fails the test, saying what it
    /// waited for, if `work` ends first or the wait takes longer than the failure bound of real time.
    pub(crate) async fn driven_until_asleep<F: Future>(
        &self,
        work: &mut Pin<&mut F>,
        wait: Wait,
        count: usize,
    ) {
        crate::test_support::within_real_time(
            "the timer the test orders its move on to be asleep",
            async {
                tokio::select! {
                    biased;
                    _ended = work.as_mut() => {
                        panic!("the work ended before {count} timers named {wait} were asleep")
                    }
                    () = self.until_asleep(wait, count) => {}
                }
            },
        )
        .await;
    }
}

impl TimeSource for ManualTime {
    fn now(&self) -> Moment {
        self.moment()
    }

    fn wall(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH + WALL_START + self.state().now
    }

    fn sleep_until(&self, wait: Wait, until: Moment) -> Sleep {
        Box::pin(Sleeping {
            time: self.clone(),
            until,
            wait,
            id: None,
        })
    }
}

struct Sleeping {
    time: ManualTime,
    until: Moment,
    wait: Wait,
    id: Option<u64>,
}

impl Future for Sleeping {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        let mut state = self.time.state();
        let reached = Moment::after_start(state.now) >= self.until;
        if let Some(id) = self.id {
            state.asleep.retain(|sleeper| sleeper.id != id);
        }
        if reached {
            drop(state);
            self.id = None;
            if std::pin::pin!(tokio::task::coop::consume_budget())
                .poll(context)
                .is_pending()
            {
                return Poll::Pending;
            }
            self.time.shared.changed.notify_waiters();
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
        self.time.shared.changed.notify_waiters();
        Poll::Pending
    }
}

impl Drop for Sleeping {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            self.time.state().asleep.retain(|sleeper| sleeper.id != id);
            self.time.shared.changed.notify_waiters();
        }
    }
}

#[cfg(test)]
#[path = "manual_time_test.rs"]
mod manual_time_test;
