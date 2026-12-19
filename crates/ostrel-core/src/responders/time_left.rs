//! What an attempt has left, as a node tells its responder.

use std::time::Duration;

use ostrel_gateway_proto::identifiers::Ts;

/// What an attempt has left at `now`: the earlier of the call's deadline and the attempt's own, less `now`,
/// and nothing once that instant has come.
pub fn time_left(deadline: Ts, attempt_deadline: Option<Ts>, now: Ts) -> Duration {
    let ends = attempt_deadline.map_or(deadline, |own| own.min(deadline));
    let micros = ends.unix_micros().saturating_sub(now.unix_micros());
    Duration::from_micros(u64::try_from(micros).unwrap_or(0))
}

#[cfg(test)]
#[path = "time_left_test.rs"]
mod time_left_test;
