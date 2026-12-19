use ostrel_config::{CelExpression, OpGlob, QuotaConfig, QuotaKind, QuotaMode};
use ostrel_gateway_proto::ostrel::{Quota, quota};

use super::*;
use crate::op_policy::{EffectiveOpPolicy, builtin_policy};
use crate::semantic_rules::SemanticRule;
use crate::semantic_rules::test_contracts::{described, fixture_method, from_op};

const QUOTAS_PATH: &str = "acme.orders.v1.Orders/Create#ostrel.op.quotas";

fn cluster(name: &str, globs: &[&str]) -> QuotaConfig {
    QuotaConfig {
        name: name.to_owned(),
        ops: globs
            .iter()
            .map(|glob| glob.parse::<OpGlob>().unwrap())
            .collect(),
        kind: QuotaKind::Rate,
        key: CelExpression::new("tenant"),
        rate_per_second: Some(1.0),
        burst: Some(1),
        max_in_flight: None,
        mode: QuotaMode::Exact,
    }
}

fn op_quota(name: &str) -> Quota {
    Quota {
        name: name.to_owned(),
        kind: quota::Kind::Rate.into(),
        key: "tenant".to_owned(),
        rate_per_second: Some(1.0),
        burst: Some(1),
        ..Quota::default()
    }
}

fn policy(names: &[&str]) -> EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.quotas = from_op(names.iter().map(|name| op_quota(name)).collect());
    policy
}

fn found(names: &[&str], cluster_quotas: &[QuotaConfig]) -> Vec<SemanticViolation> {
    let method = fixture_method("Create");
    violations(&ResolvedOp::new(&method, &policy(names)), cluster_quotas)
}

fn message(name: &str, glob: &str) -> String {
    format!(
        "quota `{name}` has the name of cluster quota `{name}`, whose op glob `{glob}` covers this op, so every call to the op ends `REJECTED/POLICY_INVALID`"
    )
}

#[test]
fn a_cluster_quota_of_the_same_name_whose_glob_is_the_op_is_a_warning() {
    let found = found(
        &["per-sku"],
        &[cluster("per-sku", &["acme.orders.v1.Orders/Create"])],
    );

    assert_eq!(
        described(&found),
        [(
            SemanticRule::QuotaNameCluster,
            QUOTAS_PATH,
            message("per-sku", "acme.orders.v1.Orders/Create").as_str()
        )]
    );
}

#[test]
fn a_cluster_quota_of_the_same_name_whose_glob_covers_the_op_by_a_wildcard_is_a_warning() {
    for glob in [
        "acme.*",
        "*",
        "acme.orders.v1.Orders/*",
        "*/Create",
        "acme.*.v1.*",
    ] {
        let found = found(&["per-sku"], &[cluster("per-sku", &[glob])]);

        assert_eq!(
            described(&found),
            [(
                SemanticRule::QuotaNameCluster,
                QUOTAS_PATH,
                message("per-sku", glob).as_str()
            )],
            "glob `{glob}`"
        );
    }
}

#[test]
fn a_cluster_quota_of_the_same_name_whose_glob_does_not_cover_the_op_is_no_warning() {
    for glob in [
        "acme.billing.*",
        "acme.orders.v1.Orders/Cancel",
        "acme.orders.v1.Orders/Creat",
        "other.*",
    ] {
        assert_eq!(
            found(&["per-sku"], &[cluster("per-sku", &[glob])]),
            [],
            "glob `{glob}`"
        );
    }
}

#[test]
fn a_cluster_quota_that_covers_the_op_under_a_name_one_character_off_is_no_warning() {
    for name in ["per-sku2", "per-sk", "Per-sku", "per_sku", "per-sku "] {
        assert_eq!(
            found(&["per-sku"], &[cluster(name, &["acme.*"])]),
            [],
            "name `{name}`"
        );
    }
}

#[test]
fn an_op_without_quotas_or_a_cluster_without_quotas_is_no_warning() {
    assert_eq!(found(&[], &[cluster("per-sku", &["acme.*"])]), []);
    assert_eq!(found(&["per-sku"], &[]), []);
}

#[test]
fn the_first_glob_of_the_cluster_quota_that_covers_the_op_is_the_one_named() {
    let found = found(
        &["per-sku"],
        &[cluster(
            "per-sku",
            &["acme.billing.*", "acme.orders.*", "acme.*"],
        )],
    );

    assert_eq!(
        found
            .iter()
            .map(|violation| violation.message.as_str())
            .collect::<Vec<_>>(),
        [message("per-sku", "acme.orders.*")]
    );
}

#[test]
fn each_quota_of_the_op_is_a_warning_in_the_order_of_the_op_and_names_its_own_cluster_quota() {
    let found = found(
        &["b-quota", "free", "a-quota"],
        &[
            cluster("a-quota", &["acme.orders.v1.Orders/Create"]),
            cluster("b-quota", &["acme.*"]),
            cluster("elsewhere", &["acme.*"]),
        ],
    );

    assert_eq!(
        found
            .iter()
            .map(|violation| violation.message.clone())
            .collect::<Vec<_>>(),
        [
            message("b-quota", "acme.*"),
            message("a-quota", "acme.orders.v1.Orders/Create"),
        ]
    );
}

#[test]
fn two_cluster_quotas_of_one_name_that_both_cover_the_op_are_one_warning_naming_the_first() {
    let found = found(
        &["per-sku"],
        &[
            cluster("per-sku", &["acme.orders.*"]),
            cluster("per-sku", &["acme.*"]),
        ],
    );

    assert_eq!(
        found
            .iter()
            .map(|violation| violation.message.as_str())
            .collect::<Vec<_>>(),
        [message("per-sku", "acme.orders.*")]
    );
}
