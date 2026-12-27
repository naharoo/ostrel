//! Whether the Backend confirms the admissions of a node, which decides if an arriving admission is sent to it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ostrel_auth::user_auth::{MonotonicNow, RefusalLog};
use ostrel_backend::BackendError;

use crate::admission::admit_retry::{ADMIT_TRY_FLOOR, TryEnd};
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
    refusing: Arc<AtomicBool>,
    state: Arc<Mutex<State>>,
}

/// A node starts `Confirming`: nothing is held back until [`UNCONFIRMED_ATTEMPTS_TO_OPEN`] attempts in a row
/// go unconfirmed. It leaves `NotConfirming` only when an attempt is confirmed, so the admissions that probe are
/// the only way back, and no timer or task runs for it. The first admission after it opened probes at once: the
/// interval runs from a probe, never from the opening.
enum State {
    Confirming { unconfirmed_run: u32 },
    NotConfirming { last_probe: Option<Duration> },
}

/// What the confirmation says of an arriving admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The Backend confirms, so the admission is sent as any other.
    Sent,
    /// The Backend does not confirm, and this admission is the one that tests it.
    Probe,
    /// The Backend does not confirm, and the node refuses the admission ahead of it.
    Refused,
}

/// A change of whether the Backend confirms admissions, which the log says.
#[derive(Clone, Copy)]
enum Transition {
    Opened { unconfirmed_attempts: u32 },
    Closed,
}

impl BackendConfirmation {
    /// A confirmation that says its changes at most as often as `transitions` lets a refusal be said.
    pub fn new(now: MonotonicNow, transitions: RefusalLog) -> Self {
        Self {
            now,
            transitions,
            refusing: Arc::new(AtomicBool::new(false)),
            state: Arc::new(Mutex::new(State::Confirming { unconfirmed_run: 0 })),
        }
    }

    /// Whether an admission that arrives with `left` of its time is sent to the Backend: always while it
    /// confirms, and while it does not, the one admission that arrives once [`PROBE_INTERVAL`] ran out since
    /// the last was sent, if it has time for a try: one with less is refused and takes no probe slot.
    pub fn admits(&self, left: Duration) -> bool {
        self.verdict(left) != Verdict::Refused
    }

    /// As [`BackendConfirmation::admits`], and whether what it let through is the probe, which takes the slot.
    pub fn verdict(&self, left: Duration) -> Verdict {
        if !self.refusing.load(Ordering::Acquire) {
            return Verdict::Sent;
        }
        let now = (self.now)();
        match &mut *self.locked() {
            State::Confirming { .. } => Verdict::Sent,
            State::NotConfirming { last_probe } => {
                let due = last_probe.is_none_or(|last| now.saturating_sub(last) >= PROBE_INTERVAL);
                if !due || left < ADMIT_TRY_FLOOR {
                    return Verdict::Refused;
                }
                *last_probe = Some(now);
                Verdict::Probe
            }
        }
    }

    /// An attempt the Backend answered, whatever the answer.
    pub fn confirmed(&self) {
        let transition = {
            let mut state = self.locked();
            let was_refusing = matches!(*state, State::NotConfirming { .. });
            *state = State::Confirming { unconfirmed_run: 0 };
            self.refusing.store(false, Ordering::Release);
            was_refusing.then_some(Transition::Closed)
        };
        self.said(transition);
    }

    /// An attempt whose result the Backend did not confirm: it may have run.
    pub fn unconfirmed(&self) {
        let transition = {
            let mut state = self.locked();
            match &mut *state {
                State::Confirming { unconfirmed_run } => {
                    *unconfirmed_run += 1;
                    let unconfirmed_attempts = *unconfirmed_run;
                    if unconfirmed_attempts >= UNCONFIRMED_ATTEMPTS_TO_OPEN {
                        *state = State::NotConfirming { last_probe: None };
                        self.refusing.store(true, Ordering::Release);
                        Some(Transition::Opened {
                            unconfirmed_attempts,
                        })
                    } else {
                        None
                    }
                }
                State::NotConfirming { .. } => None,
            }
        };
        self.said(transition);
    }

    /// Takes what an attempt's end says: a Backend that may have run the attempt is unconfirmed; an answer, or
    /// a refusal the Backend gave, is confirmed; an attempt that provably did not run, that the node itself
    /// refused, or that the caller's deadline ended, says nothing of the Backend. A Backend too slow for its
    /// own command timeout is `Ambiguous`, which is how a slow Backend is told from a caller in a hurry.
    pub fn observed(&self, end: &TryEnd<'_>) {
        match end {
            TryEnd::Answered(Ok(_)) => self.confirmed(),
            TryEnd::DeadlineReached
            | TryEnd::Answered(Err(LocalAdmitError::ShareUnenforceable(_))) => {}
            TryEnd::Answered(Err(LocalAdmitError::Backend(error))) => match error {
                BackendError::NotExecuted { .. } => {}
                BackendError::Ambiguous { .. } | BackendError::Internal { .. } => {
                    self.unconfirmed();
                }
                BackendError::Conflict { .. } | BackendError::Invalid { .. } => self.confirmed(),
            },
        }
    }

    fn said(&self, transition: Option<Transition>) {
        let Some(transition) = transition else {
            return;
        };
        let Some(transitions_not_said) = self.transitions.backend_confirmation_changed() else {
            return;
        };
        match transition {
            Transition::Opened {
                unconfirmed_attempts,
            } => tracing::warn!(
                unconfirmed_attempts,
                transitions_not_said,
                "recent admissions went unconfirmed: the node refuses admissions ahead of the Backend and probes it"
            ),
            Transition::Closed => tracing::info!(
                transitions_not_said,
                "the Backend confirms admissions again: the node no longer refuses them ahead of it"
            ),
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
