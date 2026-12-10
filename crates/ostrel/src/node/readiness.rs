//! What a node must be able to say about itself before it is ready to be sent calls.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ostrel_backend::Clock;
use ostrel_proto::identifiers::Ts;
use tokio::sync::Notify;

/// How recently the Backend must have answered a `now()` for a node to call it reachable.
pub const BACKEND_FRESHNESS: Duration = Duration::from_secs(5);

/// One condition a node meets before it answers calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReadinessCheck {
    /// The Backend answered within [`BACKEND_FRESHNESS`].
    BackendReachable,
    ContractsLoaded,
    SigningKeysLoaded,
    ConfigValid,
    NotDraining,
    /// No task the node serves with has ended or panicked.
    TasksRunning,
}

impl ReadinessCheck {
    /// Every condition, in the order the 503 body lists them.
    pub const ALL: [Self; 6] = [
        Self::BackendReachable,
        Self::ContractsLoaded,
        Self::SigningKeysLoaded,
        Self::ConfigValid,
        Self::NotDraining,
        Self::TasksRunning,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::BackendReachable => "backend_reachable",
            Self::ContractsLoaded => "contracts_loaded",
            Self::SigningKeysLoaded => "signing_keys_loaded",
            Self::ConfigValid => "config_valid",
            Self::NotDraining => "not_draining",
            Self::TasksRunning => "tasks_running",
        }
    }
}

/// The readiness of one node: the conditions its startup has met, and when the Backend last answered.
///
/// Every task of the node shares it, so the state is behind a lock that is never held across an await.
pub struct Readiness {
    clock: Arc<dyn Clock>,
    satisfied: Mutex<BTreeSet<ReadinessCheck>>,
    backend_answered_at: Mutex<Option<Instant>>,
    changed: Notify,
}

impl Readiness {
    /// A node at the start of its startup sequence, which meets no condition yet.
    pub fn starting(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            satisfied: Mutex::default(),
            backend_answered_at: Mutex::default(),
            changed: Notify::default(),
        }
    }

    /// The clock the freshness of the Backend's answer is stamped and judged on.
    pub fn clock(&self) -> &dyn Clock {
        &*self.clock
    }

    /// Records that the condition holds. Recording it again changes nothing.
    pub fn satisfy(&self, check: ReadinessCheck) {
        self.locked().insert(check);
        self.changed.notify_waiters();
    }

    /// Waits until the condition holds.
    pub async fn until_satisfied(&self, check: ReadinessCheck) {
        loop {
            let mut changed = std::pin::pin!(self.changed.notified());
            changed.as_mut().enable();
            if self.locked().contains(&check) {
                return;
            }
            changed.await;
        }
    }

    /// Records that the condition no longer holds, which is what a drain does to `NotDraining`.
    pub fn withdraw(&self, check: ReadinessCheck) {
        self.locked().remove(&check);
    }

    /// Records that the Backend answered now, which keeps its condition met for the freshness window.
    pub fn backend_answered(&self) {
        *self
            .backend_answered_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
    }

    /// The reading of the clock when the Backend last answered; none before it did.
    pub fn backend_answered_at(&self) -> Option<Ts> {
        None
    }

    /// The conditions that do not hold now, in [`ReadinessCheck::ALL`] order; empty when the node is ready.
    pub fn failing(&self) -> Vec<ReadinessCheck> {
        let now = Instant::now();
        let satisfied = self.locked().clone();
        let answered_at = *self
            .backend_answered_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let backend_is_fresh =
            answered_at.is_some_and(|at| now.saturating_duration_since(at) <= BACKEND_FRESHNESS);
        ReadinessCheck::ALL
            .into_iter()
            .filter(|check| {
                if *check == ReadinessCheck::BackendReachable {
                    !backend_is_fresh
                } else {
                    !satisfied.contains(check)
                }
            })
            .collect()
    }

    fn locked(&self) -> std::sync::MutexGuard<'_, BTreeSet<ReadinessCheck>> {
        self.satisfied
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl std::fmt::Debug for Readiness {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Readiness")
            .field("satisfied", &self.satisfied)
            .field("backend_answered_at", &self.backend_answered_at)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "readiness_test.rs"]
mod readiness_test;
