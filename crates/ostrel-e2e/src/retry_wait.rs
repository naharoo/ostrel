//! How the `retry_after` of a throttled call is read against the wait it was spent for.
//!
//! The nodes of a cluster on a manual clock stand still between the advances of a scenario, so the wait a throttle
//! is spent for is the whole of it, exactly.

use std::time::Duration;

/// What a throttled call is told to wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    None,
    Zero,
    Whole,
    Other(Duration),
}

impl Wait {
    /// The wait `retry_after` is: `Whole` when it is `whole` exactly, and `Other` with its value when it is not.
    pub fn of(retry_after: Option<Duration>, whole: Duration) -> Self {
        match retry_after {
            None => Self::None,
            Some(wait) if wait.is_zero() => Self::Zero,
            Some(wait) if wait == whole => Self::Whole,
            Some(wait) => Self::Other(wait),
        }
    }
}

#[cfg(test)]
#[path = "retry_wait_test.rs"]
mod retry_wait_test;
