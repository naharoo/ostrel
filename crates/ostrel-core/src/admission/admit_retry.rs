//! The admission of a call in the Backend, with the retries the call's budget allows.

use std::collections::hash_map::DefaultHasher;
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::types::{Admission, DedupRecordState, NewCall};
use ostrel_backend::{Backend, BackendError};
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::RetryOn;
use ostrel_proto::ostrel::internal::v1::policy_snapshot;
use tokio::time::Instant;

use crate::quotas::local::LocalAdmitError;

/// The shortest a retry ever waits, so a node never spins against a Backend that answers at once.
pub const BACKOFF_FLOOR: Duration = Duration::from_millis(50);

/// The longest a retry waits, whatever the number of tries made.
pub const BACKOFF_CAP: Duration = Duration::from_secs(2);

/// The least time a try needs to be answered. A wait that would leave less before the deadline is not taken.
pub const ADMIT_TRY_FLOOR: Duration = Duration::from_millis(100);

/// How many times a call may be admitted when its policy does not retry `UNAVAILABLE`.
pub const ADMIT_TRIES: NonZeroU32 = match NonZeroU32::new(3) {
    Some(tries) => tries,
    None => NonZeroU32::MIN,
};

/// The admission failures a call's policy retries until the call's deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdmitRetryOn {
    pub throttled: bool,
    pub unavailable: bool,
}

impl AdmitRetryOn {
    pub const NONE: Self = Self {
        throttled: false,
        unavailable: false,
    };

    pub fn of(retry_on: &[RetryOn]) -> Self {
        Self {
            throttled: retry_on.contains(&RetryOn::Throttled),
            unavailable: retry_on.contains(&RetryOn::Unavailable),
        }
    }

    /// What the policy snapshot of a call retries; a value this node does not know retries nothing.
    pub fn of_snapshot(retry: Option<&policy_snapshot::Retry>) -> Self {
        let listed: Vec<RetryOn> = retry
            .into_iter()
            .flat_map(|retry| retry.retry_on.iter())
            .filter_map(|value| RetryOn::try_from(*value).ok())
            .collect();
        Self::of(&listed)
    }
}

/// How many times a call may be admitted, and which failures go on until the deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdmitRetryBudget {
    tries: NonZeroU32,
    retry_on: AdmitRetryOn,
}

impl AdmitRetryBudget {
    pub fn new(tries: NonZeroU32) -> Self {
        Self {
            tries,
            retry_on: AdmitRetryOn::NONE,
        }
    }

    #[must_use]
    pub fn retrying_on(self, retry_on: AdmitRetryOn) -> Self {
        Self { retry_on, ..self }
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
    /// A quota refused the call, and the policy does not retry it or its `retry_after` ends past the deadline.
    Throttled {
        quota: String,
        retry_after: Duration,
    },
    /// The Backend rejected the admission as invalid: it never ran, and sending it again changes nothing. What
    /// the node built contradicts itself, so the detail is for the node's log only.
    Invalid { detail: String },
    /// This node cannot enforce its own share of a quota as the policy defines it: the admission never ran.
    ShareUnenforceable { detail: String },
    /// The Backend answered with something else than this call's admission.
    Contradicted(Admission),
}

/// Admits the call, retrying with the same `call_id` while the budget allows. A policy that retries `THROTTLED`
/// waits out the quota's `retry_after`, and one that retries `UNAVAILABLE` keeps trying until the deadline;
/// both wait at least the backoff floor between tries and stop before a wait would leave a try less than
/// [`ADMIT_TRY_FLOOR`] before the deadline.
pub async fn admit_with_retries(
    backend: &dyn Backend,
    call: &NewCall,
    budget: AdmitRetryBudget,
    until_deadline: Duration,
) -> Result<AdmitAnswer, AdmitFailure> {
    admit_through(
        |call| async { backend.admit(call).await.map_err(LocalAdmitError::Backend) },
        call,
        budget,
        until_deadline,
    )
    .await
}

/// [`admit_with_retries`] for an admission that is more than one Backend call: `attempt` is run for every
/// try, and answers as `Backend::admit` does.
pub async fn admit_through<F, Attempt>(
    attempt: F,
    call: &NewCall,
    budget: AdmitRetryBudget,
    until_deadline: Duration,
) -> Result<AdmitAnswer, AdmitFailure>
where
    F: Fn(NewCall) -> Attempt,
    Attempt: Future<Output = Result<Admission, LocalAdmitError>>,
{
    let started = Instant::now();
    let mut tries = 0_u32;
    let mut failed_tries = 0_u32;
    let mut every_try_proved_not_executed = true;
    loop {
        let remaining = until_deadline.saturating_sub(started.elapsed());
        tries = tries.saturating_add(1);
        let delay = match tokio::time::timeout(remaining, attempt(call.clone())).await {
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
            Ok(Ok(Admission::Throttled { quota, retry_after })) => {
                let wait = backoff(&call.call_id, tries).max(retry_after);
                let waited_out = until_deadline.saturating_sub(started.elapsed());
                if !budget.retry_on.throttled || !leaves_time_for_a_try(wait, waited_out) {
                    return Err(AdmitFailure::Throttled { quota, retry_after });
                }
                tracing::debug!(
                    call_id = %call.call_id,
                    %quota,
                    ?wait,
                    "the admission was throttled; it is tried again"
                );
                wait
            }
            Ok(Ok(admission)) => return Err(AdmitFailure::Contradicted(admission)),
            Ok(Err(LocalAdmitError::ShareUnenforceable(unenforceable))) => {
                return Err(AdmitFailure::ShareUnenforceable {
                    detail: unenforceable.to_string(),
                });
            }
            Ok(Err(LocalAdmitError::Backend(BackendError::Invalid { detail }))) => {
                return Err(AdmitFailure::Invalid { detail });
            }
            Ok(Err(LocalAdmitError::Backend(error))) => {
                if !error.proves_not_executed() {
                    every_try_proved_not_executed = false;
                }
                if !error.is_retryable() {
                    return Err(AdmitFailure::Ambiguous);
                }
                failed_tries += 1;
                if !budget.retry_on.unavailable && failed_tries >= budget.tries.get() {
                    break;
                }
                let wait = backoff(&call.call_id, tries);
                if !leaves_time_for_a_try(wait, until_deadline.saturating_sub(started.elapsed())) {
                    break;
                }
                wait
            }
            Err(_no_answer) => return Err(AdmitFailure::Ambiguous),
        };
        tokio::time::sleep(delay).await;
    }
    if every_try_proved_not_executed {
        Err(AdmitFailure::Unavailable)
    } else {
        Err(AdmitFailure::Ambiguous)
    }
}

/// Whether a wait of `wait` leaves, of the `left` time, the least a try needs to be answered.
fn leaves_time_for_a_try(wait: Duration, left: Duration) -> bool {
    left.saturating_sub(wait) >= ADMIT_TRY_FLOOR
}

/// How long the node waits before the try after `tries` tries: bounded exponential backoff whose window
/// doubles from twice the floor to the cap, half of it fixed and half of it jittered, the same for the same
/// call and try, so it is never below the floor.
pub fn backoff(call_id: &CallId, tries: u32) -> Duration {
    let window = (BACKOFF_FLOOR * 2)
        .saturating_mul(2_u32.saturating_pow(tries.max(1) - 1))
        .min(BACKOFF_CAP);
    let half = window / 2;
    let jitter_micros = u64::try_from(half.as_micros()).unwrap_or(u64::MAX);
    let mut hasher = DefaultHasher::new();
    call_id.hash(&mut hasher);
    tries.hash(&mut hasher);
    half + Duration::from_micros(hasher.finish() % jitter_micros.saturating_add(1))
}

#[cfg(test)]
#[path = "admit_retry_test.rs"]
mod admit_retry_test;
