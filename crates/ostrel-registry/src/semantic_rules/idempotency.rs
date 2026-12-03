use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::{LimitValue, PolicyField};

/// `IDEMPOTENCY_REQUIRES_UNARY` and `DEDUP_WINDOW_LT_TIMEOUT`, which judge only idempotent ops: the dedup window
/// of an op without an idempotency key source is never used.
pub(super) fn violations(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let policy = op.policy();
    let key_source = &policy.idempotency.key_source;
    if key_source.value.is_none() {
        return Vec::new();
    }
    let mut found = Vec::new();
    if op.is_streaming() {
        found.push(op.violation(
            SemanticRule::IdempotencyRequiresUnary,
            PolicyField::IdempotencyKeySource.path(),
            key_source.source,
            format!(
                "idempotency requires the `REQUEST_RESPONSE` exchange pattern, not `{}`",
                op.exchange_pattern_name()
            ),
        ));
    }
    let window = &policy.idempotency.window;
    if window.value < policy.timeout.value {
        found.push(op.violation(
            SemanticRule::DedupWindowLtTimeout,
            PolicyField::IdempotencyWindow.path(),
            window.source,
            format!(
                "`idempotency.window` {} is shorter than `timeout` {}",
                LimitValue::from(window.value),
                LimitValue::from(policy.timeout.value)
            ),
        ));
    }
    found
}

#[cfg(test)]
#[path = "idempotency_test.rs"]
mod idempotency_test;
