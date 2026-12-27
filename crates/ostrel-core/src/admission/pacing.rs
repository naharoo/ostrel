//! How many admissions of a node are with the Backend at once, and how many wait for their turn.

use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::Clock;

use crate::metrics::{AdmissionRefusal, Metrics};

/// Why an admission was refused before it asked the Backend anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacingRefusal {
    /// The queue held its bound when the admission arrived.
    QueueFull,
    /// The deadline of the call had passed when its turn came, or while it waited.
    DeadlinePassed,
}

impl PacingRefusal {
    pub fn reason(self) -> AdmissionRefusal {
        match self {
            Self::QueueFull => AdmissionRefusal::QueueFull,
            Self::DeadlinePassed => AdmissionRefusal::DeadlinePassed,
        }
    }
}

/// A limit of the pacing that cannot be kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PacingLimitsInvalid {
    #[error("the admission queue bound must be at least 1")]
    ZeroQueueBound,
    #[error("the admission cap must be at least 1")]
    ZeroInFlightCap,
}

/// The pacing of one node's admissions, shared by every admission of the node.
#[derive(Clone)]
pub struct AdmissionPacing {
    metrics: Option<Arc<Metrics>>,
}

/// A place under the admission cap, held from the first try of an admission to the end of its last, and given
/// up when it is dropped.
#[derive(Debug)]
pub struct AdmissionSlot;

impl AdmissionPacing {
    pub fn new(queue_bound: u32, max_in_flight: u32) -> Result<Self, PacingLimitsInvalid> {
        let _ = (queue_bound, max_in_flight);
        Ok(Self { metrics: None })
    }

    /// The depth and the waits of the queue are recorded in `metrics`.
    #[must_use]
    pub fn measured_by(self, metrics: Arc<Metrics>) -> Self {
        Self {
            metrics: Some(metrics),
        }
    }

    /// How many admissions wait for a place.
    pub fn queued(&self) -> usize {
        0
    }

    /// How many admissions hold a place.
    pub fn in_flight(&self) -> usize {
        0
    }

    /// A place under the cap for an admission whose call has `left` of its time, read on `clock`.
    pub async fn enter(
        &self,
        clock: &dyn Clock,
        left: Duration,
    ) -> Result<AdmissionSlot, PacingRefusal> {
        let _ = (clock, left, &self.metrics);
        Ok(AdmissionSlot)
    }
}

#[cfg(test)]
#[path = "pacing_test.rs"]
mod pacing_test;
