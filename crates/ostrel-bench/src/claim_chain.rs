//! The claims a registration makes to reach one invocation behind many it passes over: a claim is bounded, so
//! one that stops at the bound answers a continuation and the next claim goes on from it.

use std::time::Duration;

/// What the claims made so far came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The claim took nothing and answered a continuation: the next claim goes on from it.
    Continue,
    /// The claim took the invocation.
    Taken,
    /// The claim took more than the one invocation the queue holds for the registration.
    TookMore(usize),
    /// The claim took nothing and has no continuation: there is nothing to reach.
    Nothing,
}

/// The claims made, and the time they took in all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClaimChain {
    claims: usize,
    time: Duration,
}

impl ClaimChain {
    /// A chain in which no claim was made.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// One claim made: how long it took, how many invocations it took and whether it answered a continuation.
    pub fn record(&mut self, took: Duration, invocations: usize, continues: bool) -> Step {
        self.claims += 1;
        self.time += took;
        match (invocations, continues) {
            (0, true) => Step::Continue,
            (0, false) => Step::Nothing,
            (1, _) => Step::Taken,
            (more, _) => Step::TookMore(more),
        }
    }

    /// How many claims were made.
    #[must_use]
    pub fn claims(&self) -> usize {
        self.claims
    }

    /// The time the claims took, summed.
    #[must_use]
    pub fn time(&self) -> Duration {
        self.time
    }
}

#[cfg(test)]
#[path = "claim_chain_test.rs"]
mod claim_chain_test;
