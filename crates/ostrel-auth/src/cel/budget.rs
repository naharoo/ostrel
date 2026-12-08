use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use cel::Interrupt;

const WITHIN_BUDGET: u8 = 0;
const COST_EXHAUSTED: u8 = 1;
const TIME_EXHAUSTED: u8 = 2;

/// Which bound stopped an evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Exhaustion {
    Cost,
    Time,
}

/// The cost and time bounds of one evaluation.
///
/// The interpreter polls it once per comprehension iteration, which is the only place where evaluation time is not
/// bounded by the expression's size; once tripped, the whole evaluation fails, whatever `||`, `&&` or a
/// comprehension would have made of an ordinary error.
pub(crate) struct EvaluationBudget {
    iteration_allowance: u64,
    /// `None` when the timeout is too large to add to an `Instant`: no deadline can be reached, and the cost
    /// bound still holds.
    deadline: Option<Instant>,
    iterations: AtomicU64,
    exhaustion: AtomicU8,
}

impl EvaluationBudget {
    pub(crate) fn new(iteration_allowance: u64, timeout: Duration) -> Self {
        Self {
            iteration_allowance,
            deadline: Instant::now().checked_add(timeout),
            iterations: AtomicU64::new(0),
            exhaustion: AtomicU8::new(WITHIN_BUDGET),
        }
    }

    pub(crate) fn exhaustion(&self) -> Option<Exhaustion> {
        match self.exhaustion.load(Ordering::Relaxed) {
            COST_EXHAUSTED => Some(Exhaustion::Cost),
            TIME_EXHAUSTED => Some(Exhaustion::Time),
            _ => None,
        }
    }
}

impl Interrupt for EvaluationBudget {
    fn is_interrupted(&self) -> bool {
        if self.exhaustion().is_some() {
            return true;
        }
        let iterations = self
            .iterations
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        let tripped = if iterations > self.iteration_allowance {
            COST_EXHAUSTED
        } else if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            TIME_EXHAUSTED
        } else {
            return false;
        };
        self.exhaustion.store(tripped, Ordering::Relaxed);
        true
    }
}

#[cfg(test)]
#[path = "budget_test.rs"]
mod budget_test;
