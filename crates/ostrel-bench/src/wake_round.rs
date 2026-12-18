//! What the claims of one enqueue came to, as the herd benchmark reads them from the registrations the node's
//! wake woke. A woken registration claims in a chain, each claim going on from the continuation of the one
//! before, and each claim that stops at the bound wakes another registration.

use std::time::{Duration, Instant};

/// The claims that followed one enqueue, in the order they were reported.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WakeRound {
    claims: usize,
    taken: usize,
    time: Duration,
    first_taken: Option<Instant>,
    chains: usize,
    chains_ended: usize,
}

impl WakeRound {
    /// A round in which no claim was reported yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// One claim of a registration: when it ended, how long it took and how many invocations it took.
    pub fn record(&mut self, at: Instant, took: Duration, got: usize) {
        self.claims += 1;
        self.taken += got;
        self.time += took;
        if got > 0 {
            self.first_taken = Some(self.first_taken.map_or(at, |first| first.min(at)));
        }
    }

    /// A registration began a chain of claims, woken by the node.
    pub fn chain_began(&mut self) {
        self.chains += 1;
    }

    /// A chain of claims ended: its last claim answered no continuation.
    pub fn chain_ended(&mut self) {
        self.chains_ended += 1;
    }

    /// How many chains began.
    #[must_use]
    pub fn chains(&self) -> usize {
        self.chains
    }

    /// The chains that began and have not ended.
    #[must_use]
    pub fn open_chains(&self) -> usize {
        self.chains.saturating_sub(self.chains_ended)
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

    /// Whether the wake has gone as far as it goes: an invocation was taken and every chain of claims it woke has
    /// ended. A claim that found nothing says nothing of it, since a chain still running makes those too.
    #[must_use]
    pub fn is_settled(&self) -> bool {
        self.taken > 0 && self.chains > 0 && self.open_chains() == 0
    }
}

#[cfg(test)]
#[path = "wake_round_test.rs"]
mod wake_round_test;
