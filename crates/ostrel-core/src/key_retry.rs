//! Asking again for a key the provider could not give.

use std::time::Duration;

use ostrel_gateway_proto::identifiers::Ts;

use crate::admission::admit_retry::{ADMIT_TRY_FLOOR, BACKOFF_FLOOR};
use crate::node_clock::{NodeClock, instant_after};
use crate::payload_seal::SealFailure;

/// What `step` made of the key, and whether it was asked again for it: the time passed in between.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Retried<T> {
    pub(crate) value: T,
    pub(crate) waited: bool,
}

/// Runs `step` again after the backoff floor for as long as it fails for a key the provider could not give, as
/// against refused to give, and the wait leaves the admission try floor of the time until `deadline`.
pub(crate) async fn retried_for_a_key<T, F, Fut>(
    clock: &NodeClock,
    deadline: Ts,
    step: F,
) -> Result<Retried<T>, SealFailure>
where
    F: Fn() -> Fut,
    Fut: Future<Output = Result<T, SealFailure>>,
{
    let mut waited = false;
    loop {
        let failure = match step().await {
            Ok(value) => return Ok(Retried { value, waited }),
            Err(failure) => failure,
        };
        let left = time_left_until(clock, deadline);
        if !failure.is_transient() || left.saturating_sub(BACKOFF_FLOOR) < ADMIT_TRY_FLOOR {
            return Err(failure);
        }
        waited = true;
        let local = clock.local();
        if let Some(wake_at) = instant_after(local.now(), BACKOFF_FLOOR) {
            local.sleep_until(wake_at).await;
        }
    }
}

fn time_left_until(clock: &NodeClock, deadline: Ts) -> Duration {
    let Ok(now) = clock.backend_now() else {
        return Duration::ZERO;
    };
    let left = deadline.unix_micros().saturating_sub(now.unix_micros());
    Duration::from_micros(u64::try_from(left).unwrap_or(0))
}

#[cfg(test)]
#[path = "key_retry_test.rs"]
mod key_retry_test;
