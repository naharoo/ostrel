//! What an attempt has left, as a node tells its responder.

use std::time::Duration;

use ostrel_proto::identifiers::Ts;

/// What an attempt has left at `now`: the earlier of the call's deadline and the attempt's own, less `now`,
/// and nothing once that instant has come.
pub fn time_left(deadline: Ts, attempt_deadline: Option<Ts>, now: Ts) -> Duration {
    let _ = (deadline, attempt_deadline, now);
    Duration::ZERO
}

#[cfg(test)]
#[path = "time_left_test.rs"]
mod time_left_test;
