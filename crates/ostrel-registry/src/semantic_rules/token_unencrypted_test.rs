use ostrel_config::{ClusterConfig, ListenerConfig};

use super::*;
use crate::op_policy::{EffectiveOpPolicy, SourceLayer, Sourced, builtin_policy};
use crate::semantic_rules::test_contracts::{cel_compiler, described, fixture_method, from_op};
use crate::semantic_rules::{SemanticRule, SemanticRules};

const FORWARD_TOKEN_PATH: &str = "acme.orders.v1.Orders/Create#ostrel.op.forward_token";

const UNENCRYPTED: &str = "`forward_token` keeps the user token of each call unencrypted in the Backend until the call ends, because the cluster has no `crypto.payload_encryption` provider";

/// `internal` accepts user tokens; `public` does not.
fn listeners() -> Vec<ListenerConfig> {
    ClusterConfig::from_yaml(
        "\
cluster:
  name: test
backend:
  kind: memory
listeners:
  - name: internal
    kind: grpc
    bind: 0.0.0.0:7700
    expose: [internal]
  - name: public
    kind: http
    bind: 0.0.0.0:7701
    expose: [public]
    accept_user_auth: false
",
    )
    .expect("test config parses")
    .listeners
}

fn forwarding(expose: &[&str]) -> EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.forward_token = from_op(true);
    policy.expose = from_op(expose.iter().map(|&label| label.to_owned()).collect());
    policy
}

fn violations_of(policy: &EffectiveOpPolicy, payload_encryption: bool) -> Vec<SemanticViolation> {
    let method = fixture_method("Create");
    violations(&ResolvedOp::new(&method, policy), payload_encryption)
}

/// What every rule says of `policy` where the cluster has, or has no, payload encryption provider.
fn every_rule_says(policy: &EffectiveOpPolicy, payload_encryption: bool) -> Vec<SemanticRule> {
    let method = fixture_method("Create");
    let cel = cel_compiler();
    let listeners = listeners();
    SemanticRules::new(&cel, &listeners, &[])
        .with_payload_encryption(payload_encryption)
        .check(&[ResolvedOp::new(&method, policy)])
        .expect("only warnings")
        .into_iter()
        .map(|violation| violation.rule)
        .collect()
}

#[test]
fn an_op_that_forwards_its_token_with_no_encryption_provider_is_a_warning() {
    assert_eq!(
        described(&violations_of(&forwarding(&["internal"]), false)),
        [(
            SemanticRule::ForwardTokenUnencrypted,
            FORWARD_TOKEN_PATH,
            UNENCRYPTED
        )]
    );
}

#[test]
fn an_op_that_forwards_its_token_with_an_encryption_provider_is_no_warning() {
    assert_eq!(violations_of(&forwarding(&["internal"]), true), []);
}

#[test]
fn an_op_that_forwards_no_token_is_no_warning_whether_or_not_there_is_a_provider() {
    let mut policy = forwarding(&["internal"]);
    policy.forward_token = from_op(false);

    assert_eq!(violations_of(&policy, false), []);
    assert_eq!(violations_of(&policy, true), []);
}

#[test]
fn a_forward_token_set_by_the_service_or_the_cluster_warns_as_one_set_by_the_op_does() {
    for layer in [SourceLayer::Service, SourceLayer::Cluster] {
        let mut policy = forwarding(&["internal"]);
        policy.forward_token = Sourced::new(true, layer);

        assert_eq!(violations_of(&policy, false).len(), 1, "{layer:?}");
    }
}

#[test]
fn the_unencrypted_warning_fires_alone_where_a_listener_serves_the_user_token() {
    assert_eq!(
        every_rule_says(&forwarding(&["internal"]), false),
        [SemanticRule::ForwardTokenUnencrypted]
    );
}

#[test]
fn the_rule_of_a_token_no_listener_can_produce_fires_alone_where_a_provider_is_configured() {
    assert_eq!(
        every_rule_says(&forwarding(&["public"]), true),
        [SemanticRule::TokenForward]
    );
}

#[test]
fn the_two_forward_token_rules_both_fire_where_both_causes_hold_and_neither_hides_the_other() {
    assert_eq!(
        every_rule_says(&forwarding(&["public"]), false),
        [
            SemanticRule::TokenForward,
            SemanticRule::ForwardTokenUnencrypted
        ]
    );
}

#[test]
fn neither_forward_token_rule_fires_where_neither_cause_holds() {
    assert_eq!(every_rule_says(&forwarding(&["internal"]), true), []);
}
