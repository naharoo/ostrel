//! Whether the Backend confirms the admissions of a node, which decides if an arriving admission is sent to it.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ostrel_auth::user_auth::MonotonicNow;

/// How many consecutive attempts the Backend fails to confirm before the node refuses admissions ahead of it.
pub const UNCONFIRMED_ATTEMPTS_TO_OPEN: u32 = 3;

/// How often, while the node refuses admissions ahead of the Backend, one arriving admission is sent to it.
pub const PROBE_INTERVAL: Duration = Duration::from_secs(1);

/// What a node knows of whether its Backend confirms admissions, shared by every admission of the node.
#[derive(Clone)]
pub struct BackendConfirmation {
    now: MonotonicNow,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    unconfirmed_run: u32,
    last_probe: Option<Duration>,
}

impl BackendConfirmation {
    pub fn new(now: MonotonicNow) -> Self {
        Self {
            now,
            state: Arc::default(),
        }
    }

    /// Whether an admission that arrives now is sent to the Backend.
    pub fn admits(&self) -> bool {
        let _ = (&self.now, &self.state);
        true
    }

    /// An attempt the Backend answered, whatever the answer.
    pub fn confirmed(&self) {}

    /// An attempt whose result the Backend did not confirm: it may have run.
    pub fn unconfirmed(&self) {}
}

#[cfg(test)]
#[path = "backend_confirmation_test.rs"]
mod backend_confirmation_test;
