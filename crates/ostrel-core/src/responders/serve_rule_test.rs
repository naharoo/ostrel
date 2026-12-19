use std::collections::BTreeMap;
use std::time::SystemTime;

use ostrel_auth::authz::{Denial, ServeRule};
use ostrel_auth::cel::ClientIdentity;
use ostrel_config::CelExpression;
use ostrel_gateway_proto::identifiers::GroupName;
use ostrel_registry::op_policy::{EffectiveOpPolicy, SourceLayer, Sourced, builtin_policy};

use super::*;
use crate::test_support::{authz_defaults, cel_compiler, config, op};

fn responder(client_id: &str) -> ClientIdentity {
    ClientIdentity {
        id: client_id.to_owned(),
        labels: BTreeMap::from([("tenant".to_owned(), "acme".to_owned())]),
    }
}

fn group(name: &str) -> GroupName {
    name.parse().expect("the test group name is valid")
}

/// The test cluster's policy for an op without options: `authz.serve` is the cluster default.
fn cluster_policy() -> EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.authz.serve = Sourced::new(config().auth.authz.default_serve, SourceLayer::Cluster);
    policy
}

fn with_op_serve_rule(source: &str) -> EffectiveOpPolicy {
    let mut policy = cluster_policy();
    policy.authz.serve = Sourced::new(CelExpression::new(source), SourceLayer::Op);
    policy
}

fn authorize(
    policy: &EffectiveOpPolicy,
    client: &ClientIdentity,
    group: &GroupName,
) -> Result<(), ServeDenied> {
    authorize_serve(
        policy,
        client,
        &op("acme.orders.v1.Orders/Create"),
        group,
        &cel_compiler(),
        &authz_defaults(),
        SystemTime::UNIX_EPOCH,
    )
}

#[test]
fn an_op_without_a_rule_of_its_own_falls_back_to_the_cluster_default() {
    let policy = cluster_policy();

    assert_eq!(
        authorize(&policy, &responder("orders-app"), &group("eu")),
        Ok(())
    );
    assert_eq!(
        authorize(&policy, &responder("billing-app"), &group("eu")),
        Err(ServeDenied::Denied(Denial::RuleNotSatisfied))
    );
}

#[test]
fn a_contract_rule_wins_over_the_cluster_default() {
    let policy = with_op_serve_rule("client.id == 'billing-app'");

    assert_eq!(
        authorize(&policy, &responder("billing-app"), &group("eu")),
        Ok(())
    );
    assert_eq!(
        authorize(&policy, &responder("orders-app"), &group("eu")),
        Err(ServeDenied::Denied(Denial::RuleNotSatisfied))
    );
}

#[test]
fn a_rule_reads_the_group_the_responder_registers_for() {
    let policy = with_op_serve_rule("group == 'eu'");

    assert_eq!(
        authorize(&policy, &responder("orders-app"), &group("eu")),
        Ok(())
    );
    assert_eq!(
        authorize(&policy, &responder("orders-app"), &group("us")),
        Err(ServeDenied::Denied(Denial::RuleNotSatisfied))
    );
}

#[test]
fn a_rule_reads_the_op_being_registered() {
    let policy = with_op_serve_rule("op.id == 'acme.orders.v1.Orders/Create'");
    let by_method = with_op_serve_rule("op.method == 'Create'");

    assert_eq!(
        authorize(&policy, &responder("orders-app"), &group("eu")),
        Ok(())
    );
    assert_eq!(
        authorize(&by_method, &responder("orders-app"), &group("eu")),
        Ok(())
    );
}

#[test]
fn a_rule_that_cannot_be_evaluated_denies() {
    let policy = with_op_serve_rule("client.labels['zone'] == 'eu-west-1a'");

    let denied = authorize(&policy, &responder("orders-app"), &group("eu"));

    assert!(
        matches!(
            denied,
            Err(ServeDenied::Denied(Denial::EvaluationFailed(_)))
        ),
        "{denied:?}"
    );
}

#[test]
fn a_contract_rule_that_no_longer_compiles_refuses_the_registration() {
    let source = "serves(group)";
    let error = ServeRule::compile_contract(&cel_compiler(), &CelExpression::new(source))
        .expect_err("the test expression names no known function");

    assert_eq!(
        authorize(
            &with_op_serve_rule(source),
            &responder("orders-app"),
            &group("eu")
        ),
        Err(ServeDenied::Uncompilable(error))
    );
}

#[test]
fn a_rule_no_contract_supplied_is_the_default_compiled_at_config_load() {
    let mut policy = cluster_policy();
    policy.authz.serve = Sourced::new(CelExpression::new("group == 'never'"), SourceLayer::Cluster);

    assert_eq!(
        authorize(&policy, &responder("orders-app"), &group("eu")),
        Ok(()),
        "every layer below a contract's carries the cluster default itself, already compiled"
    );
    assert_eq!(
        authorize(&policy, &responder("billing-app"), &group("eu")),
        Err(ServeDenied::Denied(Denial::RuleNotSatisfied))
    );
}
