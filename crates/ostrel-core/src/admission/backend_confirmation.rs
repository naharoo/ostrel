//! Whether the Backend confirms the admissions of a node, which decides if an arriving admission is sent to it.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use ostrel_auth::user_auth::{MonotonicNow, RefusalLog};
use ostrel_backend::BackendError;

use crate::admission::admit_retry::TryEnd;
use crate::quotas::local::LocalAdmitError;

/// How many consecutive attempts the Backend fails to confirm before the node refuses admissions ahead of it.
pub const UNCONFIRMED_ATTEMPTS_TO_OPEN: u32 = 3;

/// How often, while the node refuses admissions ahead of the Backend, one arriving admission is sent to it.
pub const PROBE_INTERVAL: Duration = Duration::from_secs(1);

/// What a node knows of whether its Backend confirms admissions, shared by every admission of the node.
#[derive(Clone)]
pub struct BackendConfirmation {
    now: MonotonicNow,
    transitions: RefusalLog,
    state: Arc<Mutex<State>>,
}

/// A node starts `Confirming`: nothing is held back until [`UNCONFIRMED_ATTEMPTS_TO_OPEN`] attempts in a row
/// go unconfirmed. It leaves `NotConfirming` only when an attempt is confirmed, so the admissions that probe are
/// the only way back, and no timer or task runs for it.
enum State {
    Confirming { unconfirmed_run: u32 },
    NotConfirming { last_probe: Duration },
}

impl BackendConfirmation {
    pub fn new(now: MonotonicNow, transitions: RefusalLog) -> Self {
        Self {
            now,
            transitions,
            state: Arc::new(Mutex::new(State::Confirming { unconfirmed_run: 0 })),
        }
    }

    /// Whether an admission that arrives now is sent to the Backend: always while it confirms, and while it does
    /// not, the one admission that arrives once [`PROBE_INTERVAL`] ran out since the last was sent.
    pub fn admits(&self, _left: Duration) -> bool {
        let now = (self.now)();
        match &mut *self.locked() {
            State::Confirming { .. } => true,
            State::NotConfirming { last_probe } => {
                if now.saturating_sub(*last_probe) < PROBE_INTERVAL {
                    return false;
                }
                *last_probe = now;
                true
            }
        }
    }

    /// An attempt the Backend answered, whatever the answer.
    pub fn confirmed(&self) {
        let mut state = self.locked();
        if matches!(*state, State::NotConfirming { .. }) {
            tracing::info!(
                "the Backend confirms admissions again: the node no longer refuses them ahead of it"
            );
        }
        *state = State::Confirming { unconfirmed_run: 0 };
    }

    /// An attempt whose result the Backend did not confirm: it may have run.
    pub fn unconfirmed(&self) {
        let now = (self.now)();
        let mut state = self.locked();
        if let State::Confirming { unconfirmed_run } = &mut *state {
            *unconfirmed_run += 1;
            if *unconfirmed_run >= UNCONFIRMED_ATTEMPTS_TO_OPEN {
                tracing::warn!(
                    unconfirmed_attempts = *unconfirmed_run,
                    "recent admissions went unconfirmed: the node refuses admissions ahead of the Backend and probes it"
                );
                *state = State::NotConfirming { last_probe: now };
            }
        }
    }

    /// Takes what an attempt's end says: a timeout, or a Backend that may have run the attempt, is unconfirmed; an
    /// answer, or a refusal the Backend gave, is confirmed; an attempt that provably did not run, or that the node
    /// itself refused, says nothing of the Backend.
    pub fn observed(&self, end: &TryEnd<'_>) {
        match end {
            TryEnd::DeadlineReached => self.unconfirmed(),
            TryEnd::Answered(Ok(_)) => self.confirmed(),
            TryEnd::Answered(Err(LocalAdmitError::ShareUnenforceable(_))) => {}
            TryEnd::Answered(Err(LocalAdmitError::Backend(error))) => match error {
                BackendError::NotExecuted { .. } => {}
                BackendError::Ambiguous { .. } | BackendError::Internal { .. } => {
                    self.unconfirmed();
                }
                BackendError::Conflict { .. } | BackendError::Invalid { .. } => self.confirmed(),
            },
        }
    }

    fn locked(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
#[path = "backend_confirmation_test.rs"]
mod backend_confirmation_test;
