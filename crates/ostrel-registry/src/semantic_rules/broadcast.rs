use ostrel_gateway_proto::ostrel::{Dispatch, collect};

use super::violation::instead;
use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::PolicyField;

/// `BROADCAST_REQUIRES_UNARY`, `COLLECT_BROADCAST_ONLY` and `QUORUM_VALUE`.
pub(super) fn violations(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let policy = op.policy();
    let dispatch = &policy.dispatch;
    let collect_policy = &policy.collect.policy;
    let mut found = Vec::new();
    if dispatch.value == Dispatch::Broadcast && op.is_streaming() {
        found.push(op.violation(
            SemanticRule::BroadcastRequiresUnary,
            PolicyField::Dispatch.path(),
            dispatch.source,
            format!(
                "`BROADCAST` dispatch requires the `REQUEST_RESPONSE` exchange pattern, not `{}`",
                op.exchange_pattern_name()
            ),
        ));
    }
    if collect_policy.value != collect::Policy::All && dispatch.value != Dispatch::Broadcast {
        found.push(op.violation(
            SemanticRule::CollectBroadcastOnly,
            PolicyField::CollectPolicy.path(),
            collect_policy.source,
            format!(
                "collect policy `{}` requires `BROADCAST` dispatch, not `{}`",
                collect_policy.value.as_str_name(),
                dispatch.value.as_str_name()
            ),
        ));
    }
    let quorum = &policy.collect.quorum;
    if collect_policy.value == collect::Policy::Quorum && quorum.value.unwrap_or(0) == 0 {
        found.push(op.violation(
            SemanticRule::QuorumValue,
            PolicyField::CollectQuorum.path(),
            quorum.source,
            format!(
                "collect policy `QUORUM` requires `collect.quorum` of at least 1, {}",
                instead(quorum.value)
            ),
        ));
    }
    found
}

#[cfg(test)]
#[path = "broadcast_test.rs"]
mod broadcast_test;
