use ostrel_config::ClusterConfig;
use ostrel_proto::ostrel::{Quota, quota};

use super::*;
use crate::op_policy::{EffectiveOpPolicy, builtin_policy};
use crate::semantic_rules::SemanticRule;
use crate::semantic_rules::test_contracts::{cel_compiler, described, fixture_method, from_op};

const QUOTAS_PATH: &str = "acme.orders.v1.Orders/Create#ostrel.op.quotas";

/// `internal` requires client auth; `edge-a`, `mixed` and `edge-b` do not; `mixed` serves both labels.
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
    require_client_auth: false
  - name: mixed
    kind: grpc
    bind: 0.0.0.0:7702
    expose: [internal, public]
    require_client_auth: false
  - name: edge-b
    kind: http
    bind: 0.0.0.0:7703
    expose: [public]
    require_client_auth: false
",
    )
    .expect("test config parses")
    .listeners
}

fn quota_keyed(name: &str, key: &str) -> Quota {
    Quota {
        name: name.to_owned(),
        kind: quota::Kind::Rate.into(),
        key: key.to_owned(),
        rate_per_second: Some(1.0),
        burst: Some(1),
        ..Quota::default()
    }
}

fn policy(expose: &[&str], quotas: Vec<Quota>) -> EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.expose = from_op(expose.iter().map(|&label| label.to_owned()).collect());
    policy.quotas = from_op(quotas);
    policy
}

fn found(policy: &EffectiveOpPolicy, listeners: &[ListenerConfig]) -> Vec<SemanticViolation> {
    let method = fixture_method("Create");
    violations(
        &ResolvedOp::new(&method, policy),
        listeners,
        &cel_compiler(),
    )
}

fn message(quota: &str, listener: &str, label: &str) -> String {
    format!(
        "quota `{quota}` reads the caller's identity, so its key is empty for a caller nobody identified and the quota is not applied to that caller; listener `{listener}` serves label `{label}` with `require_client_auth: false`"
    )
}

#[test]
fn a_quota_keyed_by_the_client_of_an_op_an_unauthenticated_listener_serves_is_a_warning() {
    let found = found(
        &policy(&["public"], vec![quota_keyed("per-client", "client.id")]),
        &listeners(),
    );

    assert_eq!(
        described(&found)[0],
        (
            SemanticRule::QuotaKeyAnonymous,
            QUOTAS_PATH,
            message("per-client", "edge-a", "public").as_str()
        )
    );
}

#[test]
fn every_expression_that_reads_the_caller_is_a_warning() {
    for key in [
        "client.id",
        "user.subject",
        "tenant",
        "client.id + request.order_id",
        "tenant == '' ? request.order_id : tenant",
    ] {
        let found = found(
            &policy(&["internal"], vec![quota_keyed("q", key)]),
            &listeners(),
        );

        assert_eq!(
            described(&found),
            [(
                SemanticRule::QuotaKeyAnonymous,
                QUOTAS_PATH,
                message("q", "mixed", "internal").as_str()
            )],
            "key `{key}`"
        );
    }
}

#[test]
fn a_key_that_reads_nothing_of_the_caller_is_no_warning() {
    for key in [
        "'all'",
        "request.order_id",
        "op",
        "'client'",
        "request.meta.request_id",
    ] {
        assert_eq!(
            found(
                &policy(&["public", "internal"], vec![quota_keyed("q", key)]),
                &listeners()
            ),
            [],
            "key `{key}`"
        );
    }
}

#[test]
fn a_key_that_does_not_parse_is_no_warning_of_this_rule() {
    assert_eq!(
        found(
            &policy(&["public"], vec![quota_keyed("q", "client.id +")]),
            &listeners()
        ),
        []
    );
}

#[test]
fn an_op_only_listeners_that_require_client_auth_serve_is_no_warning() {
    let only_authenticated: Vec<ListenerConfig> = listeners()
        .into_iter()
        .filter(|listener| listener.name == "internal")
        .collect();

    assert_eq!(
        found(
            &policy(&["internal"], vec![quota_keyed("q", "client.id")]),
            &only_authenticated
        ),
        []
    );
}

#[test]
fn a_label_no_unauthenticated_listener_serves_is_no_warning() {
    assert_eq!(
        found(
            &policy(&["partner"], vec![quota_keyed("q", "client.id")]),
            &listeners()
        ),
        []
    );
    assert_eq!(
        found(
            &policy(&[], vec![quota_keyed("q", "client.id")]),
            &listeners()
        ),
        []
    );
}

#[test]
fn an_op_without_quotas_is_no_warning() {
    assert_eq!(found(&policy(&["public"], Vec::new()), &listeners()), []);
}

#[test]
fn every_quota_label_and_listener_triple_is_a_warning_in_quota_then_expose_then_listener_order() {
    let found = found(
        &policy(
            &["public", "internal"],
            vec![
                quota_keyed("b-quota", "tenant"),
                quota_keyed("constant", "'all'"),
                quota_keyed("a-quota", "client.id"),
            ],
        ),
        &listeners(),
    );

    let expected: Vec<String> = ["b-quota", "a-quota"]
        .into_iter()
        .flat_map(|quota| {
            [
                message(quota, "edge-a", "public"),
                message(quota, "mixed", "public"),
                message(quota, "edge-b", "public"),
                message(quota, "mixed", "internal"),
            ]
        })
        .collect();
    assert_eq!(
        found
            .iter()
            .map(|violation| violation.message.clone())
            .collect::<Vec<_>>(),
        expected
    );
}
