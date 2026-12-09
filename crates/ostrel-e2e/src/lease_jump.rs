//! Which jumps of the clock a scenario may ask a renewing advance for.

use std::time::Duration;

/// A jump of the clock that reaches the lease of every registration, those that must survive among them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "a jump of {}s reaches the lease of {}s of every registration, those that must survive among them; \
     `advance_clock_past_the_lease` is the way to cross a lease",
    .by.as_secs(),
    .lease.as_secs()
)]
pub struct JumpPastTheLease {
    pub by: Duration,
    pub lease: Duration,
}

/// Whether a jump by `by` leaves the registrations that renew their lease inside it: a jump that reaches the
/// lease ends it before any renewal can land, and the Backend then refuses the renewal.
pub fn within_the_lease(by: Duration, lease: Duration) -> Result<(), JumpPastTheLease> {
    if by < lease {
        Ok(())
    } else {
        Err(JumpPastTheLease { by, lease })
    }
}

#[cfg(test)]
#[path = "lease_jump_test.rs"]
mod lease_jump_test;
