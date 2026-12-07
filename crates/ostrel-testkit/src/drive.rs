//! Waits for something a node does on its own schedule, on a node whose clock only the test moves.

use std::future::Future;
use std::time::Duration;

use ostrel_backend::ManualClock;
use ostrel_backend::ManualClockError;

use crate::stall::Stalled;

/// How much real time passes between two steps of the clock.
pub(crate) const TICK: Duration = Duration::from_millis(250);

/// Why a drive of the clock ended without an answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DriveError {
    #[error(transparent)]
    Stalled(#[from] Stalled),
    #[error(transparent)]
    Clock(#[from] ManualClockError),
}

/// The answer of `future`, with `clock` advanced by `step` every quarter of a real second until it comes. A
/// node reaps by its Backend's time and polls in real time, so something it does after a grace period of that
/// time needs both to pass; a step much shorter than the periods a test cares about keeps the clock from
/// running past one before the node has acted on the one before it.
pub async fn advancing<T>(
    clock: &ManualClock,
    step: Duration,
    what: &str,
    after: Duration,
    future: impl Future<Output = T>,
) -> Result<T, DriveError> {
    let mut future = std::pin::pin!(future);
    let mut waited = Duration::ZERO;
    loop {
        tokio::select! {
            answer = &mut future => return Ok(answer),
            () = tokio::time::sleep(TICK) => {
                waited += TICK;
                if waited >= after {
                    return Err(Stalled { what: what.to_owned(), after }.into());
                }
                clock.advance(step)?;
            }
        }
    }
}

#[cfg(test)]
#[path = "drive_test.rs"]
mod drive_test;
