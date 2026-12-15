//! How many ends a node describes at once, and a way to wait until it describes none.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::sync::Notify;

#[derive(Default)]
struct Running {
    count: AtomicUsize,
    idle: Notify,
}

/// The descriptions in flight: at most `limit` at a time, and a count a drain waits on.
#[derive(Clone)]
pub struct PendingEnds {
    running: Arc<Running>,
    limit: usize,
}

/// The room one description takes while it runs: dropping it gives the room back.
#[must_use = "dropping the room at once gives it back"]
pub struct InFlight(Arc<Running>);

impl Drop for InFlight {
    fn drop(&mut self) {
        if self.0.count.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.idle.notify_waiters();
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
        self.running
            .count
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |count| {
                (count < self.limit).then_some(count + 1)
            })
            .ok()
            .map(|_taken| InFlight(Arc::clone(&self.running)))
    }

    /// How many descriptions are in flight now.
    pub fn in_flight(&self) -> usize {
        self.running.count.load(Ordering::SeqCst)
    }

    /// Completes once no description is in flight.
    pub async fn idle(&self) {
        loop {
            let released = self.running.idle.notified();
            tokio::pin!(released);
            released.as_mut().enable();
            if self.running.count.load(Ordering::SeqCst) == 0 {
                return;
            }
            released.await;
        }
    }
}

#[cfg(test)]
#[path = "pending_test.rs"]
mod pending_test;
