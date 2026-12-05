//! The admission of a call in the Backend, with the retries the call's budget allows.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::Backend;
use ostrel_backend::types::{Admission, DedupRecordState, NewCall};
use ostrel_proto::identifiers::CallId;
use tokio::time::Instant;

/// The longest a retry waits before the next try.
const BACKOFF_BASE: Duration = Duration::from_millis(50);

/// How many times a call may be admitted.
pub const ADMIT_TRIES: NonZeroU32 = match NonZeroU32::new(3) {
    Some(tries) => tries,
    None => NonZeroU32::MIN,
};

/// How many times a call may be admitted, and how long they may take together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdmitRetryBudget {
    tries: NonZeroU32,
    within: Duration,
}

impl AdmitRetryBudget {
    pub fn new(tries: NonZeroU32, within: Duration) -> Self {
        Self { tries, within }
    }

    /// The budget of a Backend whose commands time out after `command_timeout`: three tries within three
    /// command timeouts.
    pub fn of_command_timeout(command_timeout: Duration) -> Option<Self> {
        Some(Self::new(ADMIT_TRIES, command_timeout.checked_mul(3)?))
    }
}

/// How the Backend answered the admission of a call it accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmitAnswer {
    /// The call was admitted, now or by an earlier try of the same call id.
    New,
    /// The key the call claims is held by `call_id`, by a request equal to this one.
    Attached {
        call_id: CallId,
        record_state: DedupRecordState,
    },
    /// The key the call claims is held by `call_id`, by another request.
    Conflict { call_id: CallId },
}

/// Why the admission of a call did not succeed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmitFailure {
    /// Every try proved that the admission never ran: the call ends `UNAVAILABLE`.
    Unavailable,
    /// A try may have run: the call ends `INTERNAL/BACKEND_AMBIGUOUS`.
    Ambiguous,
    /// The Backend answered with something else than this call's admission.
    Contradicted(Admission),
}

/// Admits the call, retrying with the same `call_id` while the budget allows. A call that claims no key can only
/// be admitted; any other answer to it, like a throttle before quotas exist, is a contradiction.
pub async fn admit_with_retries(
    backend: &dyn Backend,
    call: &NewCall,
    budget: AdmitRetryBudget,
    until_deadline: Duration,
) -> Result<AdmitAnswer, AdmitFailure> {
    let window = budget.within.min(until_deadline);
    let started = Instant::now();
    let mut failed_tries = 0_u32;
    let mut every_try_proved_not_executed = true;
    while failed_tries < budget.tries.get() {
        let remaining = window.saturating_sub(started.elapsed());
        match tokio::time::timeout(remaining, backend.admit(call.clone())).await {
            Ok(Ok(Admission::Admitted { call_id, .. })) if call_id == call.call_id => {
                return Ok(AdmitAnswer::New);
            }
            Ok(Ok(Admission::Attached {
                call_id,
                record_state,
                ..
            })) if call.dedup.is_some() => {
                return Ok(AdmitAnswer::Attached {
                    call_id,
                    record_state,
                });
            }
            Ok(Ok(Admission::Conflict { call_id, .. })) if call.dedup.is_some() => {
                return Ok(AdmitAnswer::Conflict { call_id });
            }
            Ok(Ok(admission)) => return Err(AdmitFailure::Contradicted(admission)),
            Ok(Err(error)) => {
                if !error.proves_not_executed() {
                    every_try_proved_not_executed = false;
                }
                if !error.is_retryable() {
                    return Err(AdmitFailure::Ambiguous);
                }
            }
            Err(_no_answer) => return Err(AdmitFailure::Ambiguous),
        }
        failed_tries += 1;
        let remaining = window.saturating_sub(started.elapsed());
        if remaining.is_zero() || failed_tries >= budget.tries.get() {
            break;
        }
        tokio::time::sleep(backoff(&call.call_id, failed_tries).min(remaining)).await;
    }
    if every_try_proved_not_executed {
        Err(AdmitFailure::Unavailable)
    } else {
        Err(AdmitFailure::Ambiguous)
    }
}

/// How long the node waits before the next try: full jitter over the backoff of the failed tries, the same
/// for the same call. The window saturates at `u64::MAX` microseconds and is never zero, so the jitter always
/// has a modulus to divide by.
pub fn backoff(call_id: &CallId, failed_tries: u32) -> Duration {
    let base = BACKOFF_BASE.saturating_mul(2_u32.saturating_pow(failed_tries.max(1) - 1));
    let micros = u64::try_from(base.as_micros()).unwrap_or(u64::MAX).max(1);
    let mut hasher = DefaultHasher::new();
    call_id.hash(&mut hasher);
    Duration::from_micros(hasher.finish() % micros)
}

#[cfg(test)]
#[path = "admit_retry_test.rs"]
mod admit_retry_test;
