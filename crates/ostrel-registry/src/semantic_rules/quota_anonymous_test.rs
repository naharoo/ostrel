use ostrel_config::ClusterConfig;
use ostrel_gateway_proto::ostrel::{Quota, quota};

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
    found_for(policy, listeners, Some(""))
}

/// What the rule says where the cluster gives a caller nobody identified `tenant`, or none can be resolved.
fn found_for(
    policy: &EffectiveOpPolicy,
    listeners: &[ListenerConfig],
    tenant: Option<&str>,
) -> Vec<SemanticViolation> {
    let method = fixture_method("Create");
    violations(
        &ResolvedOp::new(&method, policy),
        listeners,
        &cel_compiler(),
        tenant,
    )
}

const LEFT_OUT: &str = "is keyed by who calls: its key is empty for a caller that no client identified and whose user token gives no attribute the key reads, so the quota is left out of that caller's calls";
const REJECTED: &str = "is keyed by who calls: its key cannot be computed for a caller that no client identified and whose user token gives no attribute the key reads, so every call of that caller is rejected with `QUOTA_KEY_UNRESOLVED`";
const UNDETERMINED: &str = "is keyed by who calls and by the call: for a caller that no client identified and whose user token gives no attribute the key reads, its key may be empty, so the quota is left out of the call, or may not be computable, so the call is rejected with `QUOTA_KEY_UNRESOLVED`, and which it is depends on the call";

fn message_of(clause: &str, quota: &str, listener: &str, label: &str) -> String {
    format!(
        "quota `{quota}` {clause}; listener `{listener}` serves label `{label}` with `require_client_auth: false`"
    )
}

fn message(quota: &str, listener: &str, label: &str) -> String {
    message_of(LEFT_OUT, quota, listener, label)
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
fn each_kind_of_key_that_reads_the_caller_says_what_happens_to_a_caller_nobody_identified() {
    for (key, clause) in [
        ("client.id", LEFT_OUT),
        ("tenant", LEFT_OUT),
        ("has(user.subject) ? user.subject : client.id", LEFT_OUT),
        ("user.subject", REJECTED),
        ("client.labels.team", REJECTED),
        ("client.id + '/' + user.subject", REJECTED),
        ("client.id + request.order_id", UNDETERMINED),
        ("tenant == '' ? request.order_id : tenant", UNDETERMINED),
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
                message_of(clause, "q", "mixed", "internal").as_str()
            )],
            "key `{key}`"
        );
    }
}

#[test]
fn a_key_that_computes_to_something_for_a_caller_nobody_identified_is_no_warning() {
    assert_eq!(
        found(
            &policy(
                &["public"],
                vec![quota_keyed(
                    "q",
                    "has(user.subject) ? user.subject : 'anonymous'"
                )]
            ),
            &listeners()
        ),
        []
    );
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

#[test]
fn a_key_that_reads_a_tenant_the_cluster_gives_a_caller_nobody_identified_is_no_warning() {
    let by_tenant = policy(&["public"], vec![quota_keyed("per-tenant", "tenant")]);

    assert_eq!(found_for(&by_tenant, &listeners(), Some("public")), []);
    assert_eq!(
        described(&found_for(&by_tenant, &listeners(), Some("")))
            .iter()
            .map(|(rule, _, _)| *rule)
            .collect::<Vec<_>>(),
        [SemanticRule::QuotaKeyAnonymous; 3],
        "the empty tenant is still the shared counter of edge-a, mixed and edge-b"
    );
}

#[test]
fn a_key_that_fails_for_the_tenant_the_cluster_gives_a_caller_nobody_identified_says_so() {
    let key = "tenant == 'public' ? user.subject : 'x'";
    let by_tenant = policy(&["public"], vec![quota_keyed("per-tenant", key)]);

    assert_eq!(found_for(&by_tenant, &listeners(), Some("other")), []);
    assert_eq!(
        described(&found_for(&by_tenant, &listeners(), Some("public")))
            .iter()
            .map(|(_, _, message)| message.contains("is rejected with `QUOTA_KEY_UNRESOLVED`"))
            .collect::<Vec<_>>(),
        [true, true, true]
    );
}

#[test]
fn a_cluster_that_gives_a_caller_nobody_identified_no_tenant_warns_of_no_quota_key() {
    let by_client = policy(&["public"], vec![quota_keyed("per-client", "client.id")]);

    assert_eq!(found_for(&by_client, &listeners(), None), []);
    assert_eq!(found_for(&by_client, &listeners(), Some("")).len(), 3);
}
