//! What a test's handler saw, in the order it saw it.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::Notify;

/// The calls a handler recorded. A test gives the handler a clone and keeps one, so it can assert after the
/// call returned what the handler was asked.
#[derive(Debug)]
pub struct CallLog<Call> {
    shared: Arc<Shared<Call>>,
}

#[derive(Debug)]
struct Shared<Call> {
    calls: Mutex<Vec<Call>>,
    arrived: Notify,
}

impl<Call> CallLog<Call> {
    #[must_use]
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                calls: Mutex::new(Vec::new()),
                arrived: Notify::new(),
            }),
        }
    }

    pub fn record(&self, call: Call) {
        self.lock().push(call);
        self.shared.arrived.notify_waiters();
    }

    #[must_use]
    pub fn count(&self) -> usize {
        self.lock().len()
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Call>> {
        // A call is pushed whole, so a panic elsewhere while the lock was held cannot leave one half-written.
        self.shared
            .calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl<Call: Clone> CallLog<Call> {
    #[must_use]
    pub fn recorded(&self) -> Vec<Call> {
        self.lock().clone()
    }

    /// The calls recorded, once at least `count` of them are. A test that needs a handler to have started
    /// awaits this, and bounds the wait itself.
    pub async fn wait_for(&self, count: usize) -> Vec<Call> {
        loop {
            let arrival = self.shared.arrived.notified();
            tokio::pin!(arrival);
            arrival.as_mut().enable();
            let recorded = self.recorded();
            if recorded.len() >= count {
                return recorded;
            }
            arrival.await;
        }
    }
}

impl<Call> Clone for CallLog<Call> {
    fn clone(&self) -> Self {
        Self {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl<Call> Default for CallLog<Call> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "call_log_test.rs"]
mod call_log_test;
