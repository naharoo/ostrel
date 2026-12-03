use ostrel_config::ConfigDuration;

use super::*;
use crate::op_policy::{IdempotencyKeySource, SourceLayer, Sourced, builtin_policy};
use crate::semantic_rules::SemanticRule;
use crate::semantic_rules::test_contracts::{described, fixture_method, from_op};

fn idempotent(source: IdempotencyKeySource) -> crate::op_policy::EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.idempotency.key_source = from_op(Some(source));
    policy
}

#[test]
fn non_idempotent_op_breaks_no_idempotency_rule_on_any_exchange_pattern() {
    let mut policy = builtin_policy();
    policy.timeout = from_op(ConfigDuration::from_hours(4));
    for name in ["Create", "Watch", "Upload", "Chat"] {
        let method = fixture_method(name);

        assert_eq!(
            violations(&ResolvedOp::new(&method, &policy)),
            [],
            "rpc {name}"
        );
    }
}

#[test]
fn idempotent_request_response_op_passes() {
    let method = fixture_method("Create");
    let policy = idempotent(IdempotencyKeySource::Header);

    assert_eq!(violations(&ResolvedOp::new(&method, &policy)), []);
}

#[test]
fn idempotent_streaming_op_breaks_idempotency_requires_unary() {
    let method = fixture_method("Upload");
    let policy = idempotent(IdempotencyKeySource::Field("order_id".to_owned()));

    assert_eq!(
        described(&violations(&ResolvedOp::new(&method, &policy))),
        [(
            SemanticRule::IdempotencyRequiresUnary,
            "acme.orders.v1.Orders/Upload#ostrel.op.idempotency.source",
            "idempotency requires the `REQUEST_RESPONSE` exchange pattern, not `STREAM_REQUEST`"
        )]
    );
}

#[test]
fn idempotency_from_service_defaults_on_a_streaming_op_points_at_the_service() {
    let method = fixture_method("Chat");
    let mut policy = builtin_policy();
    policy.idempotency.key_source =
        Sourced::new(Some(IdempotencyKeySource::Header), SourceLayer::Service);

    assert_eq!(
        described(&violations(&ResolvedOp::new(&method, &policy))),
        [(
            SemanticRule::IdempotencyRequiresUnary,
            "acme.orders.v1.Orders#ostrel.service_defaults.idempotency.source",
            "idempotency requires the `REQUEST_RESPONSE` exchange pattern, not `CHANNEL`"
        )]
    );
}

#[test]
fn dedup_window_equal_to_timeout_passes() {
    let method = fixture_method("Create");
    let mut policy = idempotent(IdempotencyKeySource::Header);
    policy.timeout = from_op(ConfigDuration::from_secs(30));
    policy.idempotency.window = from_op(ConfigDuration::from_secs(30));

    assert_eq!(violations(&ResolvedOp::new(&method, &policy)), []);
}

#[test]
fn dedup_window_shorter_than_timeout_breaks_dedup_window_lt_timeout() {
    let method = fixture_method("Create");
    let mut policy = idempotent(IdempotencyKeySource::Header);
    policy.timeout = from_op(ConfigDuration::from_secs(30));
    policy.idempotency.window = from_op(ConfigDuration::from_millis(29_999));

    assert_eq!(
        described(&violations(&ResolvedOp::new(&method, &policy))),
        [(
            SemanticRule::DedupWindowLtTimeout,
            "acme.orders.v1.Orders/Create#ostrel.op.idempotency.window",
            "`idempotency.window` 29s999ms is shorter than `timeout` 30s"
        )]
    );
}

#[test]
fn inherited_dedup_window_shorter_than_timeout_points_at_the_op() {
    let method = fixture_method("Create");
    let mut policy = idempotent(IdempotencyKeySource::Header);
    policy.timeout = from_op(ConfigDuration::from_hours(2));

    assert_eq!(
        described(&violations(&ResolvedOp::new(&method, &policy))),
        [(
            SemanticRule::DedupWindowLtTimeout,
            "acme.orders.v1.Orders/Create#ostrel.op.idempotency.window",
            "`idempotency.window` 1h is shorter than `timeout` 2h"
        )]
    );
}
