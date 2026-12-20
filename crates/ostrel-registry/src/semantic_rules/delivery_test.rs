use ostrel_config::ConfigDuration;

use ostrel_gateway_proto::ostrel::Delivery;

use super::*;
use crate::op_policy::{IdempotencyKeySource, SourceLayer, Sourced, builtin_policy};
use crate::semantic_rules::SemanticRule;
use crate::semantic_rules::test_contracts::{described, fixture_method, from_op};

fn at_least_once_with_key_header() -> crate::op_policy::EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.delivery = from_op(Delivery::AtLeastOnce);
    policy.idempotency.key_source = from_op(Some(IdempotencyKeySource::Header));
    policy
}

#[test]
fn builtin_policy_breaks_no_delivery_rule_on_any_exchange_pattern() {
    let policy = builtin_policy();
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
fn at_least_once_request_response_with_idempotency_passes() {
    let method = fixture_method("Create");
    let policy = at_least_once_with_key_header();

    assert_eq!(violations(&ResolvedOp::new(&method, &policy)), []);
}

#[test]
fn at_least_once_without_idempotency_breaks_alo_requires_idempotency() {
    let method = fixture_method("Create");
    let mut policy = builtin_policy();
    policy.delivery = from_op(Delivery::AtLeastOnce);

    assert_eq!(
        described(&violations(&ResolvedOp::new(&method, &policy))),
        [(
            SemanticRule::AloRequiresIdempotency,
            "acme.orders.v1.Orders/Create#ostrel.op.idempotency.source",
            "`AT_LEAST_ONCE` delivery requires `idempotency.source`: `key_field` or `key_header`"
        )]
    );
}

#[test]
fn at_least_once_streaming_op_breaks_alo_requires_unary_and_stream_alo() {
    let method = fixture_method("Watch");
    let policy = at_least_once_with_key_header();

    assert_eq!(
        described(&violations(&ResolvedOp::new(&method, &policy))),
        [
            (
                SemanticRule::AloRequiresUnary,
                "acme.orders.v1.Orders/Watch#ostrel.op.delivery",
                "`AT_LEAST_ONCE` delivery requires the `REQUEST_RESPONSE` exchange pattern, not `REQUEST_STREAM`"
            ),
            (
                SemanticRule::StreamAlo,
                "acme.orders.v1.Orders/Watch#ostrel.op.delivery",
                "the `REQUEST_STREAM` exchange pattern requires `AT_MOST_ONCE` delivery, not `AT_LEAST_ONCE`"
            ),
        ]
    );
}

#[test]
fn at_least_once_from_service_defaults_points_at_the_service() {
    let method = fixture_method("Chat");
    let mut policy = at_least_once_with_key_header();
    policy.delivery = Sourced::new(Delivery::AtLeastOnce, SourceLayer::Service);

    assert_eq!(
        described(&violations(&ResolvedOp::new(&method, &policy))),
        [
            (
                SemanticRule::AloRequiresUnary,
                "acme.orders.v1.Orders#ostrel.service_defaults.delivery",
                "`AT_LEAST_ONCE` delivery requires the `REQUEST_RESPONSE` exchange pattern, not `CHANNEL`"
            ),
            (
                SemanticRule::StreamAlo,
                "acme.orders.v1.Orders#ostrel.service_defaults.delivery",
                "the `CHANNEL` exchange pattern requires `AT_MOST_ONCE` delivery, not `AT_LEAST_ONCE`"
            ),
        ]
    );
}

#[test]
fn at_least_once_stream_request_op_breaks_both_streaming_delivery_rules() {
    let method = fixture_method("Upload");
    let policy = at_least_once_with_key_header();

    let rules: Vec<SemanticRule> = violations(&ResolvedOp::new(&method, &policy))
        .into_iter()
        .map(|violation| violation.rule)
        .collect();

    assert_eq!(
        rules,
        [SemanticRule::AloRequiresUnary, SemanticRule::StreamAlo]
    );
}

#[test]
fn max_redeliveries_set_on_an_at_most_once_op_is_a_warning() {
    let method = fixture_method("Create");
    let mut policy = builtin_policy();
    policy.max_redeliveries = from_op(5);

    assert_eq!(
        described(&violations(&ResolvedOp::new(&method, &policy))),
        [(
            SemanticRule::RedeliveriesAloOnly,
            "acme.orders.v1.Orders/Create#ostrel.op.max_redeliveries",
            "`max_redeliveries` is ignored with `AT_MOST_ONCE` delivery"
        )]
    );
}

#[test]
fn max_redeliveries_inherited_by_an_at_most_once_op_is_not_a_warning() {
    let method = fixture_method("Create");
    for source in [
        SourceLayer::Builtin,
        SourceLayer::Cluster,
        SourceLayer::Service,
    ] {
        let mut policy = builtin_policy();
        policy.max_redeliveries = Sourced::new(5, source);

        assert_eq!(
            violations(&ResolvedOp::new(&method, &policy)),
            [],
            "source {source}"
        );
    }
}

#[test]
fn max_redeliveries_set_on_an_at_least_once_op_passes() {
    let method = fixture_method("Create");
    let mut policy = at_least_once_with_key_header();
    policy.max_redeliveries = from_op(5);
    policy.timeout = from_op(ConfigDuration::from_secs(5));

    assert_eq!(violations(&ResolvedOp::new(&method, &policy)), []);
}
