use ostrel_gateway_proto::ostrel::Delivery;

use super::{ResolvedOp, SemanticRule, SemanticViolation};
use crate::op_policy::{PolicyField, SourceLayer};

/// `ALO_REQUIRES_UNARY`, `ALO_REQUIRES_IDEMPOTENCY`, `STREAM_ALO` and `REDELIVERIES_ALO_ONLY`. The last warns only
/// about a `max_redeliveries` the rpc's own `(ostrel.op)` sets: an inherited one is a default for the
/// `AT_LEAST_ONCE` ops of its service or cluster.
pub(super) fn violations(op: &ResolvedOp<'_>) -> Vec<SemanticViolation> {
    let policy = op.policy();
    let delivery = &policy.delivery;
    let mut found = Vec::new();
    if delivery.value == Delivery::AtLeastOnce && op.is_streaming() {
        found.push(op.violation(
            SemanticRule::AloRequiresUnary,
            PolicyField::Delivery.path(),
            delivery.source,
            format!(
                "`AT_LEAST_ONCE` delivery requires the `REQUEST_RESPONSE` exchange pattern, not `{}`",
                op.exchange_pattern_name()
            ),
        ));
    }
    let key_source = &policy.idempotency.key_source;
    if delivery.value == Delivery::AtLeastOnce && key_source.value.is_none() {
        found.push(op.violation(
            SemanticRule::AloRequiresIdempotency,
            PolicyField::IdempotencyKeySource.path(),
            key_source.source,
            "`AT_LEAST_ONCE` delivery requires `idempotency.source`: `key_field` or `key_header`"
                .to_owned(),
        ));
    }
    if op.is_streaming() && delivery.value != Delivery::AtMostOnce {
        found.push(op.violation(
            SemanticRule::StreamAlo,
            PolicyField::Delivery.path(),
            delivery.source,
            format!(
                "the `{}` exchange pattern requires `AT_MOST_ONCE` delivery, not `{}`",
                op.exchange_pattern_name(),
                delivery.value.as_str_name()
            ),
        ));
    }
    let max_redeliveries = &policy.max_redeliveries;
    if delivery.value == Delivery::AtMostOnce && max_redeliveries.source == SourceLayer::Op {
        found.push(op.violation(
            SemanticRule::RedeliveriesAloOnly,
            PolicyField::MaxRedeliveries.path(),
            max_redeliveries.source,
            "`max_redeliveries` is ignored with `AT_MOST_ONCE` delivery".to_owned(),
        ));
    }
    found
}

#[cfg(test)]
#[path = "delivery_test.rs"]
mod delivery_test;
