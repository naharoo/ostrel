use std::sync::{Mutex, MutexGuard, PoisonError};

/// The faults a [`FaultyBackend`](super::FaultyBackend) injects into the calls passing through it. Each count
/// set here replaces the remaining one; `capabilities` is never affected.
#[derive(Debug, Default)]
pub struct Faults {
    plan: Mutex<FaultPlan>,
}

#[derive(Debug, Default)]
struct FaultPlan {
    unavailable_calls: u32,
    duplicated_calls: u32,
    dropped_claims: u32,
    notifications: NotificationDelivery,
}

/// What a call injected as a fault fails with, as the source of the `BackendError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InjectedFault {
    #[error("the backend is unavailable (injected fault)")]
    Unavailable,
}

/// How the next call reaches the wrapped Backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Delivery {
    /// Not at all: the call fails as not executed.
    Unavailable,
    Once,
    /// The call executes, its reply is lost and it is retried: it executes again and returns the second result.
    Twice,
}

/// Whether the caller of a claim receives what it claimed, or dies right after claiming.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClaimFate {
    Kept,
    Dropped,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotificationDelivery {
    #[default]
    Delivered,
    Dropped,
}

impl Faults {
    /// The next `calls` calls fail with `NotExecuted` without reaching the wrapped Backend.
    pub fn make_unavailable(&self, calls: u32) {
        self.plan().unavailable_calls = calls;
    }

    /// The next `calls` calls that reach the wrapped Backend execute twice, as a network retry would.
    pub fn duplicate(&self, calls: u32) {
        self.plan().duplicated_calls = calls;
    }

    /// The next `claims` successful `claim_invocations` or `claim_expired` calls execute and return nothing, as
    /// if the claiming node died before acting on what it claimed.
    pub fn drop_claims(&self, claims: u32) {
        self.plan().dropped_claims = claims;
    }

    /// Subscriptions, including those already open, receive no notifications until
    /// [`deliver_notifications`](Self::deliver_notifications).
    pub fn drop_notifications(&self) {
        self.plan().notifications = NotificationDelivery::Dropped;
    }

    pub fn deliver_notifications(&self) {
        self.plan().notifications = NotificationDelivery::Delivered;
    }

    pub(crate) fn take_delivery(&self) -> Delivery {
        let mut plan = self.plan();
        if take_one(&mut plan.unavailable_calls) {
            Delivery::Unavailable
        } else if take_one(&mut plan.duplicated_calls) {
            Delivery::Twice
        } else {
            Delivery::Once
        }
    }

    pub(crate) fn take_claim_fate(&self) -> ClaimFate {
        if take_one(&mut self.plan().dropped_claims) {
            ClaimFate::Dropped
        } else {
            ClaimFate::Kept
        }
    }

    pub(crate) fn notification_delivery(&self) -> NotificationDelivery {
        self.plan().notifications
    }

    fn plan(&self) -> MutexGuard<'_, FaultPlan> {
        // Every update writes whole counters, so a panic elsewhere while the lock was held leaves a usable plan.
        self.plan.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn take_one(remaining: &mut u32) -> bool {
    let Some(left) = remaining.checked_sub(1) else {
        return false;
    };
    *remaining = left;
    true
}

#[cfg(test)]
#[path = "faults_test.rs"]
mod faults_test;
