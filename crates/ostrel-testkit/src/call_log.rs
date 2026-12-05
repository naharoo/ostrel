//! What a test's handler saw, in the order it saw it.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The calls a handler recorded. A test gives the handler a clone and keeps one, so it can assert after the
/// call returned what the handler was asked.
#[derive(Debug)]
pub struct CallLog<Call> {
    calls: Arc<Mutex<Vec<Call>>>,
}

impl<Call> CallLog<Call> {
    #[must_use]
    pub fn new() -> Self {
        Self {
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn record(&self, call: Call) {
        self.lock().push(call);
    }

    #[must_use]
    pub fn count(&self) -> usize {
        self.lock().len()
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Call>> {
        // A call is pushed whole, so a panic elsewhere while the lock was held cannot leave one half-written.
        self.calls.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<Call: Clone> CallLog<Call> {
    #[must_use]
    pub fn recorded(&self) -> Vec<Call> {
        self.lock().clone()
    }
}

impl<Call> Clone for CallLog<Call> {
    fn clone(&self) -> Self {
        Self {
            calls: Arc::clone(&self.calls),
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
