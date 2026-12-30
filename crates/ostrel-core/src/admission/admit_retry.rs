//! The admission of a call in the Backend, with the retries the call's budget allows.

use std::collections::hash_map::DefaultHasher;
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::types::{Admission, DedupRecordState, NewCall, OpClosureRefusal};
use ostrel_backend::{Backend, BackendError, Clock};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::Delivery;
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};
use ostrel_proto::ostrel::internal::v1::PolicySnapshot;
use ostrel_values::Ts;

use crate::armed_waits::{ADMISSION_BACKOFF_LABEL, announced};
use crate::node_clock::instant_after;
use crate::quotas::local::LocalAdmitError;
use crate::retry_decision::{BackoffDraw, RetryQuery, RetryRule, retry_at};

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

/// The retry rule of a call, as its admission follows it: how many tries the call's attempts allow, which
/// failures it retries and how long it waits.
#[derive(Debug, Clone, PartialEq)]
pub struct AdmissionRetry {
    rule: RetryRule,
    timeout: Duration,
    attempt_timeout: Option<Duration>,
}

impl AdmissionRetry {
    pub fn new(rule: RetryRule, timeout: Duration, attempt_timeout: Option<Duration>) -> Self {
        Self {
            rule,
            timeout,
            attempt_timeout,
        }
    }

    /// The rule of the call's policy snapshot; none for a call whose policy has no retry a node can apply.
    pub fn of_snapshot(snapshot: &PolicySnapshot) -> Option<Self> {
        let rule = RetryRule::of_snapshot(snapshot.retry.as_ref()?).ok()?;
        Some(Self::new(
            rule,
            Duration::from_millis(snapshot.timeout_ms),
            snapshot.attempt_timeout_ms.map(Duration::from_millis),
        ))
    }
}

/// How many tries a Backend call gets, and the retry rule the call's own retries follow.
#[derive(Debug, Clone, PartialEq)]
pub struct AdmitRetryBudget {
    tries: NonZeroU32,
    retry: Option<AdmissionRetry>,
}

impl AdmitRetryBudget {
    pub fn new(tries: NonZeroU32) -> Self {
        Self { tries, retry: None }
    }

    #[must_use]
    pub fn following(self, retry: Option<AdmissionRetry>) -> Self {
        Self { retry, ..self }
    }

    /// How long the node waits before retrying an admission that ended with `outcome` after `retries` retries
    /// and `elapsed` of the `until_deadline` it has, as the call's retry rule decides it; none when the rule
    /// does not retry it.
    fn wait(
        &self,
        outcome: &Outcome,
        retries: u32,
        call_id: &CallId,
        (elapsed, until_deadline): (Duration, Duration),
    ) -> Option<Duration> {
        let retry = self.retry.as_ref()?;
        let now = Ts::try_from(i64::try_from(elapsed.as_micros()).ok()?).ok()?;
        let deadline = Ts::try_from(i64::try_from(until_deadline.as_micros()).ok()?).ok()?;
        let tries = retries.saturating_add(1);
        let draw = BackoffDraw {
            below: &|bound| {
                let mut hasher = DefaultHasher::new();
                call_id.hash(&mut hasher);
                tries.hash(&mut hasher);
                hasher.finish() % bound
            },
        };
        let at = retry_at(
            &RetryQuery {
                rule: &retry.rule,
                delivery: Delivery::AtMostOnce,
                outcome,
                retries,
                now,
                deadline,
                timeout: retry.timeout,
                attempt_timeout: retry.attempt_timeout,
            },
            &draw,
        )?;
        let wait = Duration::from_micros(u64::try_from(at.unix_micros() - now.unix_micros()).ok()?);
        Some(wait.max(BACKOFF_FLOOR))
    }
}

/// How the Backend answered the admission of a call it accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmitAnswer {
    /// The call was admitted, now or by an earlier try of the same call id, at the time its shard stamped.
    New { admitted_at: Ts, deadline: Ts },
    /// The key the call claims is held by `call_id`, by a request equal to this one.
    Attached {
        call_id: CallId,
        record_state: DedupRecordState,
    },
    /// The key the call claims is held by `call_id`, by another request.
    Conflict { call_id: CallId },
}

impl AdmitAnswer {
    /// The times the shard stamped on the call, when this node made it.
    pub fn times(self) -> Option<(Ts, Ts)> {
        match self {
            Self::New {
                admitted_at,
                deadline,
            } => Some((admitted_at, deadline)),
            Self::Attached { .. } | Self::Conflict { .. } => None,
        }
    }
}

/// Why the admission of a call did not succeed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmitFailure {
    /// Every try proved that the admission never ran: the call ends `UNAVAILABLE`.
    Unavailable,
    /// Every try proved that the admission never ran, and the last was refused because the contract of the op is
    /// being deleted: the call ends `UNAVAILABLE` and says so.
    ContractBeingDeleted,
    /// A shard found the contract of the op deleted: the call ends as a call of an unknown op, and is not tried
    /// again.
    ContractDeleted,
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

/// How one try of an admission ended, as a node judges from it whether its Backend confirms admissions.
#[derive(Debug)]
pub enum TryEnd<'a> {
    Answered(&'a Result<Admission, LocalAdmitError>),
    /// The caller's deadline ran out before the try was answered: it says nothing of the Backend.
    DeadlineReached,
}

impl<'a> TryEnd<'a> {
    fn of(answer: Option<&'a Result<Admission, LocalAdmitError>>) -> Self {
        answer.map_or(Self::DeadlineReached, Self::Answered)
    }
}

/// Admits the call, retrying with the same `call_id` while the budget allows. A throttled admission, and an
/// unavailable Backend, are retried as the call's retry rule retries them: only while it lists them, the
/// attempts the call may make are not used up and a retry can finish before the deadline, after the op's
/// backoff and at least the quota's `retry_after` (every wait counted from when the try was answered, as the
/// Backend counts its `retry_after` from when its script ran), and never sooner than the backoff floor. Where the rule
/// does not retry an unavailable Backend, the call still gets the tries of the budget, each after the node's own
/// backoff, and stops before a wait would leave a try less than [`ADMIT_TRY_FLOOR`] before the deadline.
pub async fn admit_with_retries(
    backend: &dyn Backend,
    clock: &dyn Clock,
    call: &NewCall,
    budget: AdmitRetryBudget,
    until_deadline: Duration,
) -> Result<AdmitAnswer, AdmitFailure> {
    admit_through(
        |call| async { backend.admit(call).await.map_err(LocalAdmitError::Backend) },
        clock,
        call,
        budget,
        until_deadline,
        &|_| {},
    )
    .await
}

/// What a Backend answer that ends the admission says, or the answer back if it does not answer `call`.
fn settled(call: &NewCall, admission: Admission) -> Result<AdmitAnswer, Admission> {
    match admission {
        Admission::Admitted {
            call_id,
            admitted_at,
            deadline,
            ..
        } if call_id == call.call_id => Ok(AdmitAnswer::New {
            admitted_at,
            deadline,
        }),
        Admission::Attached {
            call_id,
            record_state,
            ..
        } if call.dedup.is_some() => Ok(AdmitAnswer::Attached {
            call_id,
            record_state,
        }),
        Admission::Conflict { call_id, .. } if call.dedup.is_some() => {
            Ok(AdmitAnswer::Conflict { call_id })
        }
        other @ (Admission::Admitted { .. }
        | Admission::Attached { .. }
        | Admission::Conflict { .. }
        | Admission::Throttled { .. }) => Err(other),
    }
}

/// [`admit_with_retries`] for an admission that is more than one Backend call: `attempt` is run for every
/// try, and answers as `Backend::admit` does. `observed` is told how each try ended.
pub async fn admit_through<F, Attempt>(
    attempt: F,
    clock: &dyn Clock,
    call: &NewCall,
    budget: AdmitRetryBudget,
    until_deadline: Duration,
    observed: &(dyn Fn(&TryEnd<'_>) + Sync),
) -> Result<AdmitAnswer, AdmitFailure>
where
    F: Fn(NewCall) -> Attempt,
    Attempt: Future<Output = Result<Admission, LocalAdmitError>>,
{
    let started = clock.now();
    let mut tries = 0_u32;
    let mut failed_tries = 0_u32;
    let mut every_try_proved_not_executed = true;
    let mut last_refused_for_a_deletion;
    loop {
        let tried_at = clock.now();
        let elapsed = spent_between(started, tried_at);
        let remaining = until_deadline.saturating_sub(elapsed);
        tries = tries.saturating_add(1);
        let answer = answered_before(
            clock,
            instant_after(tried_at, remaining),
            Box::pin(attempt(call.clone())),
        );
        let answer = answer.await;
        observed(&TryEnd::of(answer.as_ref()));
        let wake_at = match answer {
            Some(Ok(Admission::Throttled { quota, retry_after })) => {
                let ended = Outcome {
                    code: OutcomeCode::Throttled.into(),
                    retry_after: prost_types::Duration::try_from(retry_after).ok(),
                    ..Outcome::default()
                };
                let answered_at = clock.now();
                let spent = spent_between(started, answered_at);
                let Some((wait, wake_at)) = budget
                    .wait(&ended, tries - 1, &call.call_id, (spent, until_deadline))
                    .and_then(|wait| Some((wait, instant_after(answered_at, wait)?)))
                else {
                    return Err(AdmitFailure::Throttled { quota, retry_after });
                };
                tracing::debug!(
                    call_id = %call.call_id,
                    %quota,
                    ?wait,
                    "the admission was throttled; it is tried again"
                );
                wake_at
            }
            Some(Ok(admission)) => {
                return settled(call, admission).map_err(AdmitFailure::Contradicted);
            }
            Some(Err(LocalAdmitError::ShareUnenforceable(unenforceable))) => {
                return Err(AdmitFailure::ShareUnenforceable {
                    detail: unenforceable.to_string(),
                });
            }
            Some(Err(LocalAdmitError::Backend(BackendError::Invalid { detail }))) => {
                return Err(AdmitFailure::Invalid { detail });
            }
            Some(Err(LocalAdmitError::Backend(error))) => {
                if !error.proves_not_executed() {
                    every_try_proved_not_executed = false;
                }
                if let Some(OpClosureRefusal::Deleted { .. }) = OpClosureRefusal::of(&error) {
                    return Err(AdmitFailure::ContractDeleted);
                }
                last_refused_for_a_deletion = OpClosureRefusal::of(&error).is_some();
                if !error.is_retryable() {
                    return Err(AdmitFailure::Ambiguous);
                }
                failed_tries += 1;
                let answered_at = clock.now();
                let Some(wake_at) = unavailable_wake(
                    &budget,
                    call,
                    &UnavailableTry {
                        tries,
                        failed_tries,
                        answered_at,
                        spent: spent_between(started, answered_at),
                    },
                    until_deadline,
                ) else {
                    break;
                };
                wake_at
            }
            None => return Err(AdmitFailure::Ambiguous),
        };
        announced(&ADMISSION_BACKOFF_LABEL, clock.sleep_until(wake_at)).await;
    }
    if every_try_proved_not_executed && last_refused_for_a_deletion {
        Err(AdmitFailure::ContractBeingDeleted)
    } else if every_try_proved_not_executed {
        Err(AdmitFailure::Unavailable)
    } else {
        Err(AdmitFailure::Ambiguous)
    }
}

/// A try that found the Backend unavailable, as the wait after it is decided.
struct UnavailableTry {
    tries: u32,
    failed_tries: u32,
    answered_at: Ts,
    spent: Duration,
}

/// When to try again after an unavailable Backend: as the call's retry rule says, else after the node's own
/// backoff while the budget has tries left and a try still fits before the deadline; none ends the admission.
fn unavailable_wake(
    budget: &AdmitRetryBudget,
    call: &NewCall,
    answered: &UnavailableTry,
    until_deadline: Duration,
) -> Option<Ts> {
    let ended = Outcome {
        code: OutcomeCode::Unavailable.into(),
        ..Outcome::default()
    };
    let by_the_rule = budget
        .wait(
            &ended,
            answered.tries - 1,
            &call.call_id,
            (answered.spent, until_deadline),
        )
        .and_then(|wait| instant_after(answered.answered_at, wait));
    if by_the_rule.is_some() {
        return by_the_rule;
    }
    if answered.failed_tries >= budget.tries.get() {
        return None;
    }
    let wait = backoff(&call.call_id, answered.tries);
    let left = until_deadline.saturating_sub(answered.spent);
    instant_after(answered.answered_at, wait).filter(|_| leaves_time_for_a_try(wait, left))
}

/// The time from `started` to `at`, which is none for an `at` before `started`.
pub(super) fn spent_between(started: Ts, at: Ts) -> Duration {
    let spent = at.unix_micros().saturating_sub(started.unix_micros());
    Duration::from_micros(u64::try_from(spent).unwrap_or(0))
}

/// What `attempt` answers if it answers before the clock reads `bound`; none when it does not. A try with no
/// bound, because the call's deadline is beyond the largest time there is, waits for its answer.
async fn answered_before<T>(
    clock: &dyn Clock,
    bound: Option<Ts>,
    attempt: impl Future<Output = T>,
) -> Option<T> {
    let Some(bound) = bound else {
        return Some(attempt.await);
    };
    tokio::select! {
        biased;
        answer = attempt => Some(answer),
        () = clock.sleep_until(bound) => None,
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
