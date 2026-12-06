//! The retry decision: what follows an attempt that ended with an outcome the call can still recover from.

use std::num::NonZeroU64;
use std::time::Duration;

use ostrel_proto::identifiers::Ts;
use ostrel_proto::ostrel::gateway::v1::{Outcome, OutcomeCode};
use ostrel_proto::ostrel::internal::v1::policy_snapshot;
use ostrel_proto::ostrel::{Delivery, Jitter, RetryOn};

use crate::node_clock::instant_after;

/// The shortest time a retry must leave before the call's deadline.
const MINIMUM_HEADROOM: Duration = Duration::from_millis(100);

/// Which backoff a retry waits: a draw answering a number below the bound it is given, in microseconds. A
/// number at or above the bound wraps, so no draw leaves the jitter.
pub struct BackoffDraw<'a> {
    pub below: &'a dyn Fn(NonZeroU64) -> u64,
}

impl BackoffDraw<'static> {
    /// Every delay the jitter holds with the same probability.
    pub const UNIFORM: Self = Self { below: &uniform };
}

fn uniform(bound: NonZeroU64) -> u64 {
    rand::random_range(0..bound.get())
}

impl BackoffDraw<'_> {
    fn drawn(&self, bound: NonZeroU64) -> u64 {
        (self.below)(bound) % bound
    }
}

/// The retry rule of an op's policy snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct RetryRule {
    /// The attempts a call may make in total, the first included.
    pub max_attempts: u32,
    pub initial: Duration,
    pub multiplier: f64,
    pub max: Duration,
    pub jitter: Jitter,
    pub retry_on: Vec<RetryOn>,
    pub prefer_different_responder: bool,
}

/// Why a policy snapshot's retry is not a rule the core can apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RetryRuleError {
    #[error("the retry of the policy snapshot allows no attempt")]
    NoAttempts,
    #[error("the retry of the policy snapshot has no backoff")]
    NoBackoff,
    #[error("{value} is not a known jitter")]
    UnknownJitter { value: i32 },
    #[error("{value} is not a known retry_on value")]
    UnknownRetryOn { value: i32 },
    #[error("the backoff multiplier of the policy snapshot is not a finite number of at least 1")]
    MultiplierBelowOne,
}

impl RetryRule {
    pub fn of_snapshot(retry: &policy_snapshot::Retry) -> Result<Self, RetryRuleError> {
        if retry.max_attempts == 0 {
            return Err(RetryRuleError::NoAttempts);
        }
        let backoff = retry.backoff.as_ref().ok_or(RetryRuleError::NoBackoff)?;
        let jitter = match Jitter::try_from(backoff.jitter) {
            Ok(Jitter::Unspecified) | Err(_) => {
                return Err(RetryRuleError::UnknownJitter {
                    value: backoff.jitter,
                });
            }
            Ok(jitter) => jitter,
        };
        if !backoff.multiplier.is_finite() || backoff.multiplier < 1.0 {
            return Err(RetryRuleError::MultiplierBelowOne);
        }
        let retry_on = retry
            .retry_on
            .iter()
            .map(|value| match RetryOn::try_from(*value) {
                Ok(RetryOn::Unspecified) | Err(_) => {
                    Err(RetryRuleError::UnknownRetryOn { value: *value })
                }
                Ok(retry_on) => Ok(retry_on),
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            max_attempts: retry.max_attempts,
            initial: Duration::from_millis(backoff.initial_ms),
            multiplier: backoff.multiplier,
            max: Duration::from_millis(backoff.max_ms),
            jitter,
            retry_on,
            prefer_different_responder: retry.prefer_different_responder,
        })
    }
}

/// The `retry_on` value an attempt's outcome falls under, if any outcome of its kind can be retried.
pub fn retry_on_of(outcome: &Outcome) -> Option<RetryOn> {
    match OutcomeCode::try_from(outcome.code).ok()? {
        OutcomeCode::NoResponders => Some(RetryOn::NoResponders),
        OutcomeCode::Throttled => Some(RetryOn::Throttled),
        OutcomeCode::Overloaded => Some(RetryOn::Overloaded),
        OutcomeCode::Unavailable => Some(RetryOn::Unavailable),
        OutcomeCode::ResponderLost => Some(RetryOn::ResponderLost),
        OutcomeCode::ResponderFailed => Some(RetryOn::ResponderFailed),
        OutcomeCode::AppError => outcome
            .app_error
            .as_ref()
            .filter(|declared| declared.retryable)
            .map(|_declared| RetryOn::AppErrorRetryable),
        OutcomeCode::DeadlineExceeded => {
            (outcome.detail_code == ATTEMPT_TIMEOUT).then_some(RetryOn::AttemptTimeout)
        }
        OutcomeCode::Unspecified
        | OutcomeCode::Ok
        | OutcomeCode::Rejected
        | OutcomeCode::Cancelled
        | OutcomeCode::StreamInterrupted
        | OutcomeCode::Incomplete
        | OutcomeCode::IdempotencyConflict
        | OutcomeCode::ResultExpired
        | OutcomeCode::Internal => None,
    }
}

/// The `detail_code` of an attempt that outlived its `attempt_timeout`.
pub const ATTEMPT_TIMEOUT: &str = "ATTEMPT_TIMEOUT";

/// The `detail_code` of an attempt that reported no progress within its `progress_interval`.
pub const PROGRESS_TIMEOUT: &str = "PROGRESS_TIMEOUT";

/// Whether a handler might have run when an attempt ended with the outcome.
fn handler_may_have_run(retry_on: RetryOn) -> bool {
    match retry_on {
        RetryOn::ResponderLost | RetryOn::ResponderFailed | RetryOn::AttemptTimeout => true,
        RetryOn::NoResponders
        | RetryOn::Throttled
        | RetryOn::Overloaded
        | RetryOn::Unavailable
        | RetryOn::AppErrorRetryable
        | RetryOn::Unspecified => false,
    }
}

/// Everything the decision to retry an attempt depends on.
#[derive(Debug, Clone, Copy)]
pub struct RetryQuery<'a> {
    pub rule: &'a RetryRule,
    pub delivery: Delivery,
    /// How the attempt ended.
    pub outcome: &'a Outcome,
    /// The retries already scheduled for the call; redeliveries are not among them.
    pub retries: u32,
    pub now: Ts,
    pub deadline: Ts,
    /// The call's timeout, from which the headroom of a retry is a tenth.
    pub timeout: Duration,
    pub attempt_timeout: Option<Duration>,
}

/// When the attempt is retried, or `None` when its outcome is final: it is not one the policy retries for this
/// delivery mode, the attempts are used up, or a retry could not finish before the call's deadline.
pub fn retry_at(query: &RetryQuery<'_>, draw: &BackoffDraw<'_>) -> Option<Ts> {
    let retry_on = retry_on_of(query.outcome)?;
    if !query.rule.retry_on.contains(&retry_on) {
        return None;
    }
    if query.delivery != Delivery::AtLeastOnce && handler_may_have_run(retry_on) {
        return None;
    }
    let retry_number = query.retries.checked_add(1)?;
    if retry_number >= query.rule.max_attempts {
        return None;
    }
    let delay = backoff_delay(query.rule, retry_number, retry_after(query.outcome), draw);
    let retry_at = instant_after(query.now, delay)?;
    let headroom = retry_headroom(query.timeout, query.attempt_timeout);
    let finishes = instant_after(retry_at, headroom)?;
    (finishes <= query.deadline).then_some(retry_at)
}

/// The time an attempt needs to finish: the `attempt_timeout` where one is set, otherwise a tenth of the call's
/// timeout and never less than the minimum. A retry, and an invocation that waits for a credit, must leave it
/// before the deadline.
pub fn retry_headroom(timeout: Duration, attempt_timeout: Option<Duration>) -> Duration {
    attempt_timeout.unwrap_or_else(|| (timeout / 10).max(MINIMUM_HEADROOM))
}

/// The time an invocation that waits for a credit leaves before the deadline: what a retry needs, a tenth of the
/// call's timeout and never less than the minimum, where the call may retry, and the minimum alone where it
/// cannot.
pub fn queue_headroom(timeout: Duration, retries_allowed: bool) -> Duration {
    if retries_allowed {
        (timeout / 10).max(MINIMUM_HEADROOM)
    } else {
        MINIMUM_HEADROOM
    }
}

fn retry_after(outcome: &Outcome) -> Option<Duration> {
    let after = outcome.retry_after.as_ref()?;
    let seconds = u64::try_from(after.seconds).ok()?;
    let nanos = u32::try_from(after.nanos).ok()?;
    Some(Duration::new(seconds, nanos))
}

/// How long retry number `retry_number` (1 for the first) waits: the rule's backoff of that number, jittered,
/// and never less than the `retry_after` the failure carried.
pub fn backoff_delay(
    rule: &RetryRule,
    retry_number: u32,
    retry_after: Option<Duration>,
    draw: &BackoffDraw<'_>,
) -> Duration {
    let delay = jittered(rule.jitter, base_backoff(rule, retry_number), draw);
    retry_after.map_or(delay, |floor| delay.max(floor))
}

fn base_backoff(rule: &RetryRule, retry_number: u32) -> Duration {
    let growth = rule
        .multiplier
        .powf(f64::from(retry_number.saturating_sub(1)));
    Duration::try_from_secs_f64(rule.initial.as_secs_f64() * growth)
        .map_or(rule.max, |grown| grown.min(rule.max))
}

fn jittered(jitter: Jitter, base: Duration, draw: &BackoffDraw<'_>) -> Duration {
    let micros = u64::try_from(base.as_micros()).unwrap_or(u64::MAX);
    let spread = match jitter {
        Jitter::Full => (0, micros),
        Jitter::Equal => (micros / 2, micros - micros / 2),
        Jitter::None | Jitter::Unspecified => (micros, 0),
    };
    let (lowest, width) = spread;
    let bound = NonZeroU64::new(width.saturating_add(1)).unwrap_or(NonZeroU64::MIN);
    Duration::from_micros(lowest.saturating_add(draw.drawn(bound)))
}

#[cfg(test)]
#[path = "retry_decision_test.rs"]
mod retry_decision_test;
