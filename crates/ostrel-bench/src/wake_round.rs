//! What the claims of one enqueue came to, as the herd benchmark reads them from the registrations the node's
//! wake woke.

use std::time::{Duration, Instant};

/// The claims that followed one enqueue, in the order they were reported.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WakeRound {
    claims: usize,
    taken: usize,
    time: Duration,
    first_taken: Option<Instant>,
    claim_found_nothing: bool,
}

impl WakeRound {
    /// A round in which no claim was reported yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// One claim of a registration: when it ended, how long it took and how many invocations it took.
    pub fn record(&mut self, at: Instant, took: Duration, got: usize) {
        let _ = (at, took, got);
    }

    /// How many claims were made.
    #[must_use]
    pub fn claims(&self) -> usize {
        self.claims
    }

    /// The invocations the claims took in all.
    #[must_use]
    pub fn taken(&self) -> usize {
        self.taken
    }

    /// The time the claims took, summed.
    #[must_use]
    pub fn time(&self) -> Duration {
        self.time
    }

    /// When the first claim that took an invocation ended; absent until one did.
    #[must_use]
    pub fn first_taken(&self) -> Option<Instant> {
        self.first_taken
    }

    /// Whether the wake has gone as far as it goes: an invocation was taken and a claim after it found the queue
    /// empty, which is the claim that wakes no one.
    #[must_use]
    pub fn is_settled(&self) -> bool {
        false
    }
}

#[cfg(test)]
#[path = "wake_round_test.rs"]
mod wake_round_test;
