use ostrel_gateway_proto::ostrel::{Delivery, RetryOn};

use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::{LimitValue, PolicyField};

/// The retry conditions that never execute a request twice: the request did not reach a Responder, or the
/// Responder answered.
const SAFE_FOR_AT_MOST_ONCE: [RetryOn; 5] = [
    RetryOn::NoResponders,
    RetryOn::Throttled,
    RetryOn::Overloaded,
    RetryOn::AppErrorRetryable,
    RetryOn::Unavailable,
];

/// `RETRY_SAFETY`, `RETRY_STREAMS` and `RETRY_VALUES`.
pub(super) fn violations(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let mut found: Vec<SemanticViolation> = retry_safety(op).into_iter().collect();
    found.extend(retry_streams(op));
    found.extend(retry_values(op));
    found
}

fn retry_safety(op: &ResolvedOp<'_>) -> Option<SemanticViolation> {
    let policy = op.policy();
    let retry_on = &policy.retry.retry_on;
    let unsafe_conditions: Vec<RetryOn> = retry_on
        .value
        .iter()
        .copied()
        .filter(|condition| !SAFE_FOR_AT_MOST_ONCE.contains(condition))
        .collect();
    (policy.delivery.value == Delivery::AtMostOnce && !unsafe_conditions.is_empty()).then(|| {
        op.violation(
            SemanticRule::RetrySafety,
            PolicyField::RetryRetryOn.path(),
            retry_on.source,
            format!(
                "`AT_MOST_ONCE` delivery cannot retry on {}; it may retry only on {}",
                names(&unsafe_conditions),
                names(&SAFE_FOR_AT_MOST_ONCE)
            ),
        )
    })
}

fn names(conditions: &[RetryOn]) -> String {
    conditions
        .iter()
        .map(|condition| format!("`{}`", condition.as_str_name()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn retry_streams(op: &ResolvedOp<'_>) -> Option<SemanticViolation> {
    let max_attempts = &op.policy().retry.max_attempts;
    (op.is_streaming() && max_attempts.value != 1).then(|| {
        op.violation(
            SemanticRule::RetryStreams,
            PolicyField::RetryMaxAttempts.path(),
            max_attempts.source,
            format!(
                "the `{}` exchange pattern allows only 1 for `retry.max_attempts`, not {}",
                op.exchange_pattern_name(),
                max_attempts.value
            ),
        )
    })
}

fn retry_values(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let retry = &op.policy().retry;
    let backoff = &retry.backoff;
    let mut found = Vec::new();
    if retry.max_attempts.value == 0 {
        found.push(op.violation(
            SemanticRule::RetryValues,
            PolicyField::RetryMaxAttempts.path(),
            retry.max_attempts.source,
            "`retry.max_attempts` must be at least 1, not 0".to_owned(),
        ));
    }
    if backoff.initial.value.is_zero() {
        found.push(op.violation(
            SemanticRule::RetryValues,
            PolicyField::RetryBackoffInitial.path(),
            backoff.initial.source,
            "`retry.backoff.initial` must be greater than 0s".to_owned(),
        ));
    }
    let multiplier = backoff.multiplier.value;
    if !(multiplier.is_finite() && multiplier >= 1.0) {
        found.push(op.violation(
            SemanticRule::RetryValues,
            PolicyField::RetryBackoffMultiplier.path(),
            backoff.multiplier.source,
            format!(
                "`retry.backoff.multiplier` must be a finite number of at least 1.0, not {multiplier}"
            ),
        ));
    }
    if backoff.max.value < backoff.initial.value {
        found.push(op.violation(
            SemanticRule::RetryValues,
            PolicyField::RetryBackoffMax.path(),
            backoff.max.source,
            format!(
                "`retry.backoff.max` {} is shorter than `retry.backoff.initial` {}",
                LimitValue::from(backoff.max.value),
                LimitValue::from(backoff.initial.value)
            ),
        ));
    }
    found
}

#[cfg(test)]
#[path = "retry_test.rs"]
mod retry_test;
