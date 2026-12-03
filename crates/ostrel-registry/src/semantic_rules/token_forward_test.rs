use ostrel_config::ClusterConfig;

use super::*;
use crate::op_policy::{EffectiveOpPolicy, SourceLayer, Sourced, builtin_policy};
use crate::semantic_rules::SemanticRule;
use crate::semantic_rules::test_contracts::{described, fixture_method, from_op};

/// `internal` accepts user tokens; `edge-a` and `edge-b` serve `public` without them; `mixed` serves both labels
/// without them.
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
  - name: edge-a
    kind: http
    bind: 0.0.0.0:7701
    expose: [public]
    accept_user_auth: false
  - name: mixed
    kind: grpc
    bind: 0.0.0.0:7702
    expose: [internal, public]
    accept_user_auth: false
  - name: edge-b
    kind: http
    bind: 0.0.0.0:7703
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

fn create_violations(policy: &EffectiveOpPolicy) -> Vec<SemanticViolation> {
    let method = fixture_method("Create");
    violations(&ResolvedOp::new(&method, policy), &listeners())
}

#[test]
fn op_that_does_not_forward_tokens_passes_on_any_listener() {
    let mut policy = forwarding(&["internal", "public"]);
    policy.forward_token = from_op(false);

    assert_eq!(create_violations(&policy), []);
}

#[test]
fn forwarding_op_exposed_only_through_listeners_accepting_user_tokens_passes() {
    let method = fixture_method("Create");
    let internal_only: Vec<ListenerConfig> = listeners()
        .into_iter()
        .filter(|listener| listener.name == "internal")
        .collect();

    assert_eq!(
        violations(
            &ResolvedOp::new(&method, &forwarding(&["internal"])),
            &internal_only
        ),
        []
    );
}

#[test]
fn forwarding_op_with_a_label_no_listener_serves_passes() {
    assert_eq!(create_violations(&forwarding(&["partner"])), []);
}

#[test]
fn forwarding_op_exposed_through_a_listener_without_user_tokens_is_a_warning() {
    assert_eq!(
        described(&create_violations(&forwarding(&["internal"]))),
        [(
            SemanticRule::TokenForward,
            "acme.orders.v1.Orders/Create#ostrel.op.forward_token",
            "`forward_token` has no user token to forward from listener `mixed`, which serves label `internal` with `accept_user_auth: false`"
        )]
    );
}

#[test]
fn every_label_and_listener_pair_without_user_tokens_is_a_warning_in_expose_then_listener_order() {
    let mut policy = forwarding(&["public", "internal"]);
    policy.forward_token = Sourced::new(true, SourceLayer::Service);

    let pairs: Vec<(SemanticRule, &str, String)> = create_violations(&policy)
        .into_iter()
        .map(|violation| {
            (
                violation.rule,
                if violation.path.as_str()
                    == "acme.orders.v1.Orders#ostrel.service_defaults.forward_token"
                {
                    "service"
                } else {
                    "elsewhere"
                },
                violation.message,
            )
        })
        .collect();

    let message = |listener: &str, label: &str| {
        format!(
            "`forward_token` has no user token to forward from listener `{listener}`, which serves label `{label}` with `accept_user_auth: false`"
        )
    };
    assert_eq!(
        pairs,
        [
            (
                SemanticRule::TokenForward,
                "service",
                message("edge-a", "public")
            ),
            (
                SemanticRule::TokenForward,
                "service",
                message("mixed", "public")
            ),
            (
                SemanticRule::TokenForward,
                "service",
                message("edge-b", "public")
            ),
            (
                SemanticRule::TokenForward,
                "service",
                message("mixed", "internal")
            ),
        ]
    );
}
