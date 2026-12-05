use ostrel_config::CelExpression;

use super::super::decision::{AuthzDecision, Denial};
use super::super::test_support::{NOW, call, caller, client, compiler, group, op};
use super::*;
use crate::cel::test_support::{empty, order};
use crate::cel::{Attributes, ClientIdentity, ResultType};

fn built_in() -> AuthzDefaultRules {
    AuthzDefaultRules::compile(&compiler(), &AuthzDefaults::default()).unwrap()
}

fn privileged_client() -> ClientIdentity {
    client(
        "billing",
        &[("team", "payments"), ("tenant", "acme"), ("role", "admin")],
    )
}

#[test]
fn absent_call_rules_deny_every_caller_by_default() {
    let user: Attributes = [(
        "subject".to_owned(),
        crate::cel::AttributeValue::String("alice".to_owned()),
    )]
    .into_iter()
    .collect();

    assert_eq!(
        built_in().call().authorize(
            &privileged_client(),
            &user,
            "acme",
            &empty(order()),
            &op(),
            NOW
        ),
        AuthzDecision::Deny(Denial::RuleNotSatisfied)
    );
}

#[test]
fn absent_serve_rules_deny_every_responder_by_default() {
    assert_eq!(
        built_in()
            .serve()
            .authorize(&privileged_client(), &op(), &group("orders"), NOW),
        AuthzDecision::Deny(Denial::RuleNotSatisfied)
    );
}

#[test]
fn absent_cancel_rules_allow_the_creating_client_by_default() {
    assert_eq!(
        built_in().cancel().authorize(
            &call("billing", "user:alice"),
            &caller("billing", "user:bob"),
            &op(),
            NOW
        ),
        AuthzDecision::Allow
    );
}

#[test]
fn absent_cancel_rules_allow_the_same_non_empty_scope_by_default() {
    assert_eq!(
        built_in().cancel().authorize(
            &call("billing", "user:alice"),
            &caller("portal", "user:alice"),
            &op(),
            NOW
        ),
        AuthzDecision::Allow
    );
}

#[test]
fn absent_cancel_rules_deny_other_clients_in_other_scopes_by_default() {
    assert_eq!(
        built_in().cancel().authorize(
            &call("billing", "user:alice"),
            &caller("portal", "user:bob"),
            &op(),
            NOW
        ),
        AuthzDecision::Deny(Denial::RuleNotSatisfied)
    );
}

#[test]
fn absent_cancel_rules_never_match_two_empty_scopes_by_default() {
    assert_eq!(
        built_in()
            .cancel()
            .authorize(&call("billing", ""), &caller("portal", ""), &op(), NOW),
        AuthzDecision::Deny(Denial::RuleNotSatisfied)
    );
}

#[test]
fn absent_cancel_rules_deny_anonymous_callers_by_default() {
    assert_eq!(
        built_in()
            .cancel()
            .authorize(&call("", ""), &caller("", ""), &op(), NOW),
        AuthzDecision::Deny(Denial::AnonymousCaller)
    );
}

#[test]
fn configured_defaults_replace_the_built_in_ones() {
    let defaults = AuthzDefaults {
        default_call: CelExpression::new("true"),
        default_serve: CelExpression::new(r#"group == "orders""#),
        default_cancel: CelExpression::new("false"),
    };

    let rules = AuthzDefaultRules::compile(&compiler(), &defaults).unwrap();

    assert_eq!(
        rules.call().authorize(
            &client("billing", &[]),
            &Attributes::default(),
            "",
            &empty(order()),
            &op(),
            NOW
        ),
        AuthzDecision::Allow
    );
    assert_eq!(
        rules
            .serve()
            .authorize(&client("billing", &[]), &op(), &group("orders"), NOW),
        AuthzDecision::Allow
    );
    assert_eq!(
        rules.cancel().authorize(
            &call("billing", "user:alice"),
            &caller("billing", "user:alice"),
            &op(),
            NOW
        ),
        AuthzDecision::Deny(Denial::RuleNotSatisfied)
    );
}

#[test]
fn a_default_call_rule_referencing_the_request_is_rejected_with_its_key() {
    let defaults = AuthzDefaults {
        default_call: CelExpression::new(r#"request.id == """#),
        ..AuthzDefaults::default()
    };

    assert_eq!(
        AuthzDefaultRules::compile(&compiler(), &defaults).err(),
        Some(AuthzDefaultsError::Call(
            CompileError::RequestSchemaUnavailable
        ))
    );
}

#[test]
fn a_default_serve_rule_that_is_not_a_bool_is_rejected_with_its_key() {
    let defaults = AuthzDefaults {
        default_serve: CelExpression::new("group"),
        ..AuthzDefaults::default()
    };

    assert_eq!(
        AuthzDefaultRules::compile(&compiler(), &defaults).err(),
        Some(AuthzDefaultsError::Serve(
            CompileError::ResultTypeMismatch {
                expected: ResultType::Bool,
                found: "string".to_owned(),
            }
        ))
    );
}

#[test]
fn a_default_cancel_rule_with_an_unknown_variable_is_rejected_with_its_key() {
    let defaults = AuthzDefaults {
        default_cancel: CelExpression::new("client.id == call.client_id"),
        ..AuthzDefaults::default()
    };

    assert_eq!(
        AuthzDefaultRules::compile(&compiler(), &defaults).err(),
        Some(AuthzDefaultsError::Cancel(CompileError::UnknownVariable {
            name: "client".to_owned(),
        }))
    );
}

#[test]
fn defaults_errors_name_the_config_key() {
    let compile_error = CompileError::UnknownVariable {
        name: "client".to_owned(),
    };

    assert_eq!(
        [
            AuthzDefaultsError::Call(compile_error.clone()).to_string(),
            AuthzDefaultsError::Serve(compile_error.clone()).to_string(),
            AuthzDefaultsError::Cancel(compile_error).to_string(),
        ],
        [
            "auth.authz.default_call: unknown variable `client`",
            "auth.authz.default_serve: unknown variable `client`",
            "auth.authz.default_cancel: unknown variable `client`",
        ]
    );
}

fn allow_all() -> AuthzDefaultRules {
    AuthzDefaultRules::compile(&compiler(), &AuthzDefaults::allow_all()).unwrap()
}

#[test]
fn allow_all_defaults_allow_every_call() {
    assert_eq!(
        allow_all().call().authorize(
            &privileged_client(),
            &Attributes::default(),
            "acme",
            &empty(order()),
            &op(),
            NOW
        ),
        AuthzDecision::Allow
    );
}

#[test]
fn allow_all_defaults_allow_every_responder_to_serve() {
    assert_eq!(
        allow_all()
            .serve()
            .authorize(&privileged_client(), &op(), &group("orders"), NOW),
        AuthzDecision::Allow
    );
}

#[test]
fn allow_all_defaults_allow_a_cancel_by_a_caller_who_did_not_create_the_call() {
    assert_eq!(
        allow_all().cancel().authorize(
            &call("billing", "user:alice"),
            &caller("stranger", "user:mallory"),
            &op(),
            NOW
        ),
        AuthzDecision::Allow
    );
}
