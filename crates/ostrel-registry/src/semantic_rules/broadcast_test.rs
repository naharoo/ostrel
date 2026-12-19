use ostrel_gateway_proto::ostrel::{Dispatch, collect};

use super::*;
use crate::op_policy::{SourceLayer, Sourced, builtin_policy};
use crate::semantic_rules::SemanticRule;
use crate::semantic_rules::test_contracts::{described, fixture_method, from_op};

fn broadcast() -> crate::op_policy::EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.dispatch = from_op(Dispatch::Broadcast);
    policy
}

#[test]
fn builtin_policy_breaks_no_broadcast_rule_on_any_exchange_pattern() {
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
fn broadcast_request_response_op_passes() {
    let method = fixture_method("Create");
    let policy = broadcast();

    assert_eq!(violations(&ResolvedOp::new(&method, &policy)), []);
}

#[test]
fn broadcast_streaming_op_breaks_broadcast_requires_unary() {
    let method = fixture_method("Watch");
    let policy = broadcast();

    assert_eq!(
        described(&violations(&ResolvedOp::new(&method, &policy))),
        [(
            SemanticRule::BroadcastRequiresUnary,
            "acme.orders.v1.Orders/Watch#ostrel.op.dispatch",
            "`BROADCAST` dispatch requires the `REQUEST_RESPONSE` exchange pattern, not `REQUEST_STREAM`"
        )]
    );
}

#[test]
fn every_collect_policy_passes_on_a_broadcast_op() {
    let method = fixture_method("Create");
    for (policy_value, quorum) in [
        (collect::Policy::All, None),
        (collect::Policy::FirstOk, None),
        (collect::Policy::Quorum, Some(1)),
    ] {
        let mut policy = broadcast();
        policy.collect.policy = from_op(policy_value);
        policy.collect.quorum = from_op(quorum);

        assert_eq!(
            violations(&ResolvedOp::new(&method, &policy)),
            [],
            "collect policy {policy_value:?}"
        );
    }
}

#[test]
fn non_all_collect_policy_on_a_unicast_op_breaks_collect_broadcast_only() {
    let method = fixture_method("Create");
    let mut policy = builtin_policy();
    policy.collect.policy = Sourced::new(collect::Policy::FirstOk, SourceLayer::Service);

    assert_eq!(
        described(&violations(&ResolvedOp::new(&method, &policy))),
        [(
            SemanticRule::CollectBroadcastOnly,
            "acme.orders.v1.Orders#ostrel.service_defaults.collect.policy",
            "collect policy `FIRST_OK` requires `BROADCAST` dispatch, not `UNICAST`"
        )]
    );
}

#[test]
fn quorum_without_a_quorum_value_breaks_quorum_value() {
    let method = fixture_method("Create");
    let mut policy = broadcast();
    policy.collect.policy = from_op(collect::Policy::Quorum);

    assert_eq!(
        described(&violations(&ResolvedOp::new(&method, &policy))),
        [(
            SemanticRule::QuorumValue,
            "acme.orders.v1.Orders/Create#ostrel.op.collect.quorum",
            "collect policy `QUORUM` requires `collect.quorum` of at least 1, but it is unset"
        )]
    );
}

#[test]
fn quorum_of_zero_breaks_quorum_value() {
    let method = fixture_method("Create");
    let mut policy = broadcast();
    policy.collect.policy = from_op(collect::Policy::Quorum);
    policy.collect.quorum = from_op(Some(0));

    assert_eq!(
        described(&violations(&ResolvedOp::new(&method, &policy))),
        [(
            SemanticRule::QuorumValue,
            "acme.orders.v1.Orders/Create#ostrel.op.collect.quorum",
            "collect policy `QUORUM` requires `collect.quorum` of at least 1, not 0"
        )]
    );
}

#[test]
fn quorum_policy_on_a_unicast_streaming_op_breaks_both_collect_rules() {
    let method = fixture_method("Chat");
    let mut policy = builtin_policy();
    policy.collect.policy = from_op(collect::Policy::Quorum);

    let rules: Vec<SemanticRule> = violations(&ResolvedOp::new(&method, &policy))
        .into_iter()
        .map(|violation| violation.rule)
        .collect();

    assert_eq!(
        rules,
        [
            SemanticRule::CollectBroadcastOnly,
            SemanticRule::QuorumValue
        ]
    );
}
