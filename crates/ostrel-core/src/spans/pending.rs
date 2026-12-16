//! How many ends a node describes at once, and a way to wait until it describes none.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::Notify;

/// What the descriptions in flight share. `waiting` counts those that have neither handed their spans over nor
/// ended, among the ones of the current generation; abandoning ends a generation.
#[derive(Default)]
struct State {
    running: usize,
    waiting: usize,
    generation: u64,
}

#[derive(Default)]
struct Running {
    state: Mutex<State>,
    idle: Notify,
}

impl Running {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The descriptions in flight: at most `limit` at a time, and a count a drain waits on.
#[derive(Clone)]
pub struct PendingEnds {
    running: Arc<Running>,
    limit: usize,
}

/// The room one description takes while it runs: dropping it gives the room back.
#[must_use = "dropping the room at once gives it back"]
pub struct InFlight {
    running: Arc<Running>,
    generation: u64,
    settled: bool,
}

impl InFlight {
    /// Runs `hand_over`, which gives the spans of the description to their sink, unless the drain gave up on
    /// this description: then nothing is handed over, because the drain counted it lost.
    pub fn describing<R>(&mut self, hand_over: impl FnOnce() -> R) -> Option<R> {
        let mut state = self.running.state();
        if state.generation != self.generation {
            return None;
        }
        if !self.settled {
            self.settled = true;
            state.waiting -= 1;
        }
        Some(hand_over())
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let mut state = self.running.state();
        if !self.settled && state.generation == self.generation {
            state.waiting -= 1;
        }
        state.running -= 1;
        if state.running == 0 {
            self.running.idle.notify_waiters();
        }
    }
}

impl PendingEnds {
    pub fn new(limit: usize) -> Self {
        Self {
            running: Arc::new(Running::default()),
            limit,
        }
    }

    /// Room for one more description, or none while `limit` are in flight.
    pub fn reserve(&self) -> Option<InFlight> {
        let mut state = self.running.state();
        if state.running >= self.limit {
            return None;
        }
        state.running += 1;
        state.waiting += 1;
        Some(InFlight {
            running: Arc::clone(&self.running),
            generation: state.generation,
            settled: false,
        })
    }

    /// How many descriptions are in flight now.
    #[cfg(test)]
    pub(crate) fn in_flight(&self) -> usize {
        self.running.state().running
    }

    /// Gives up on the descriptions that have not handed their spans over: they hand over nothing from now on,
    /// and their number is the answer, so that each is counted lost exactly once.
    pub fn abandon(&self) -> usize {
        let mut state = self.running.state();
        let lost = state.waiting;
        state.waiting = 0;
        state.generation += 1;
        lost
    }

    /// Completes once no description is in flight.
    pub async fn idle(&self) {
        loop {
            let released = self.running.idle.notified();
            tokio::pin!(released);
            released.as_mut().enable();
            if self.running.state().running == 0 {
                return;
            }
            released.await;
        }
    }
}

#[cfg(test)]
#[path = "pending_test.rs"]
mod pending_test;
