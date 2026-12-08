//! How the `retry_after` of a throttled call is read against the wait it was spent for.
//!
//! The nodes of a cluster on a manual clock read it as an offset on their own time, which flows while a
//! scenario runs, so a wait falls short of the whole by no more than the real time that ran since its state was
//! written. It never exceeds the whole: the Backend applies each call at the latest time any call was given.

use std::time::{Duration, Instant};

/// The real time that has run since an instant a scenario owns, which bounds how far a `retry_after` can fall
/// short of the wait it was spent for.
#[derive(Debug, Clone, Copy)]
pub struct Stopwatch(Instant);

impl Stopwatch {
    pub fn start() -> Self {
        Self(Instant::now())
    }

    pub fn started(at: Instant) -> Self {
        Self(at)
    }

    pub fn ran(&self) -> Duration {
        self.ran_at(Instant::now())
    }

    pub fn ran_at(&self, at: Instant) -> Duration {
        at.saturating_duration_since(self.0)
    }
}

/// What a throttled call is told to wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    None,
    Zero,
    Whole,
    Other(Duration),
}

impl Wait {
    /// The wait `retry_after` is: `Whole` when it is at most `whole` and falls short of it by no more than `ran`,
    /// and `Other` with its value when it does not.
    pub fn of(retry_after: Option<Duration>, whole: Duration, ran: Duration) -> Self {
        match retry_after {
            None => Self::None,
            Some(wait) if wait.is_zero() => Self::Zero,
            Some(wait) if wait <= whole && whole.saturating_sub(wait) <= ran => Self::Whole,
            Some(wait) => Self::Other(wait),
        }
    }
}

#[cfg(test)]
#[path = "retry_wait_test.rs"]
mod retry_wait_test;
