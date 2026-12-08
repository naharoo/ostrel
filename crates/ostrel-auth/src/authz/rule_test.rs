use std::time::Duration;

use ostrel_config::CelExpression;
use prost_reflect::Value as FieldValue;

use super::super::test_support::{NOW, call, caller, client, compiler, compiler_with, group, op};
use super::*;
use crate::cel::cost::CostEstimate;
use crate::cel::test_support::{empty, order, parse, scalars};
use crate::cel::{AttributeValue, CompileError, EvaluationError, EvaluationFailure, ResultType};

fn expression(source: &str) -> CelExpression {
    CelExpression::new(source)
}

fn order_with_id(id: &str) -> DynamicMessage {
    let mut request = empty(order());
    request.set_field_by_name("id", FieldValue::String(id.to_owned()));
    request
}

fn contract_call_rule(source: &str) -> CallRule {
    CallRule::compile_contract(&compiler(), &expression(source), order()).unwrap()
}

fn authorize_call(
    rule: &CallRule,
    client_identity: &ClientIdentity,
    user: &Attributes,
) -> AuthzDecision {
    rule.authorize(
        client_identity,
        user,
        "acme",
        &order_with_id("o-1"),
        &op(),
        NOW,
    )
}

fn anyone() -> ClientIdentity {
    client("billing", &[("team", "payments")])
}

fn failed(message: &str) -> AuthzDecision {
    AuthzDecision::Deny(Denial::EvaluationFailed(EvaluationError::Failed {
        message: message.to_owned(),
        source: EvaluationFailure::invalid_value(message),
    }))
}

fn missing(key: &str) -> AuthzDecision {
    AuthzDecision::Deny(Denial::EvaluationFailed(EvaluationError::MissingValue {
        message: format!("No such key: {key}"),
    }))
}

// authz.call

#[test]
fn a_contract_call_rule_reads_the_identities_the_tenant_and_the_request() {
    let rule = contract_call_rule(
        r#"client.labels["team"] == "payments" && tenant == "acme" && request.id == "o-1" && op.method == "PlaceOrder""#,
    );

    assert_eq!(
        authorize_call(&rule, &anyone(), &Attributes::default()),
        AuthzDecision::Allow
    );
}

#[test]
fn a_contract_call_rule_that_is_false_denies() {
    let rule = contract_call_rule(r#"request.id == "o-2""#);

    assert_eq!(
        authorize_call(&rule, &anyone(), &Attributes::default()),
        AuthzDecision::Deny(Denial::RuleNotSatisfied)
    );
}

#[test]
fn a_call_rule_reading_an_absent_attribute_denies() {
    let rule = contract_call_rule(r#""admin" in user.roles"#);

    assert_eq!(
        authorize_call(&rule, &anyone(), &Attributes::default()),
        missing("roles")
    );
}

#[test]
fn a_call_rule_failing_at_runtime_denies() {
    let rule = CallRule::compile_config(&compiler(), &expression("int(client.id) > 0")).unwrap();

    assert_eq!(
        authorize_call(&rule, &client("billing", &[]), &Attributes::default()),
        failed("Error executing function 'int': string parse error: invalid digit found in string")
    );
}

#[test]
fn a_call_rule_yielding_a_non_bool_denies() {
    let rule = CallRule::compile_config(&compiler(), &expression("user.flag")).unwrap();
    let user: Attributes = [("flag".to_owned(), AttributeValue::String("yes".to_owned()))]
        .into_iter()
        .collect();

    assert_eq!(
        authorize_call(&rule, &anyone(), &user),
        AuthzDecision::Deny(Denial::EvaluationFailed(
            EvaluationError::UnexpectedResultType {
                expected: ResultType::Bool,
                found: "string".to_owned(),
            }
        ))
    );
}

#[test]
fn a_call_rule_over_the_cost_budget_denies() {
    let source = "[1, 2, 3].all(x, x > 0)";
    let estimate = CostEstimate::of(&parse(source));
    let limit = estimate.single_pass + 2 * estimate.per_iteration;
    let rule = CallRule::compile_config(
        &compiler_with(limit, Duration::from_hours(1)),
        &expression(source),
    )
    .unwrap();

    assert_eq!(
        authorize_call(&rule, &anyone(), &Attributes::default()),
        AuthzDecision::Deny(Denial::EvaluationFailed(
            EvaluationError::CostLimitExceeded { limit }
        ))
    );
}

#[test]
fn a_call_rule_past_the_evaluation_timeout_denies() {
    let timeout = Duration::from_nanos(1);
    let rule = CallRule::compile_config(
        &compiler_with(u64::MAX, timeout),
        &expression(&format!("[{}].all(x,x>0)", vec!["1"; 2000].join(","))),
    )
    .unwrap();

    assert_eq!(
        authorize_call(&rule, &anyone(), &Attributes::default()),
        AuthzDecision::Deny(Denial::EvaluationFailed(EvaluationError::Timeout {
            limit: timeout
        }))
    );
}

#[test]
fn a_call_rule_given_a_request_of_another_type_denies() {
    let rule = contract_call_rule(r#"request.id == "o-1""#);

    assert_eq!(
        rule.authorize(
            &anyone(),
            &Attributes::default(),
            "acme",
            &empty(scalars()),
            &op(),
            NOW
        ),
        AuthzDecision::Deny(Denial::EvaluationFailed(
            EvaluationError::RequestTypeMismatch {
                expected: "ostrel.test.v1.Order".to_owned(),
                provided: "ostrel.test.v1.Scalars".to_owned(),
            }
        ))
    );
}

#[test]
fn a_config_call_rule_evaluates_with_any_request() {
    let rule =
        CallRule::compile_config(&compiler(), &expression(r#"client.id == "billing""#)).unwrap();

    assert_eq!(
        rule.authorize(
            &anyone(),
            &Attributes::default(),
            "",
            &empty(scalars()),
            &op(),
            NOW
        ),
        AuthzDecision::Allow
    );
}

#[test]
fn a_config_call_rule_cannot_reference_the_request() {
    assert_eq!(
        CallRule::compile_config(&compiler(), &expression(r#"request.id == """#)).err(),
        Some(CompileError::RequestSchemaUnavailable)
    );
}

#[test]
fn a_contract_call_rule_is_checked_against_the_request_type() {
    assert_eq!(
        CallRule::compile_contract(&compiler(), &expression("request.missing == 1"), order()).err(),
        Some(CompileError::UnknownField {
            path: "request".to_owned(),
            field: "missing".to_owned(),
        })
    );
}

#[test]
fn a_contract_call_rule_is_probed_against_the_default_request() {
    assert_eq!(
        CallRule::compile_contract(&compiler(), &expression("int(client.id) > 0"), order()).err(),
        Some(CompileError::ProbeFailed {
            message: "Error executing function 'int': string parse error: cannot parse integer from empty string"
                .to_owned(),
            source: Box::new(EvaluationError::Failed {
                message: "Error executing function 'int': string parse error: cannot parse integer from empty string"
                    .to_owned(),
                source: EvaluationFailure::invalid_value(
                    "Error executing function 'int': string parse error: cannot parse integer from empty string",
                ),
            }),
        })
    );
}

#[test]
fn a_call_rule_must_yield_a_bool() {
    assert_eq!(
        CallRule::compile_config(&compiler(), &expression("client.id")).err(),
        Some(CompileError::ResultTypeMismatch {
            expected: ResultType::Bool,
            found: "string".to_owned(),
        })
    );
}

#[test]
fn a_call_rule_keeps_its_source() {
    assert_eq!(contract_call_rule("true").source(), "true");
}

// authz.serve

fn serve_rule(source: &str) -> ServeRule {
    ServeRule::compile_contract(&compiler(), &expression(source)).unwrap()
}

#[test]
fn a_serve_rule_reads_the_group() {
    let rule = serve_rule(r#"group == "eu" && client.id == "billing""#);

    assert_eq!(
        rule.authorize(&anyone(), &op(), &group("eu"), NOW),
        AuthzDecision::Allow
    );
}

#[test]
fn a_serve_rule_that_is_false_denies() {
    let rule = serve_rule(r#"group == "eu""#);

    assert_eq!(
        rule.authorize(&anyone(), &op(), &group("us"), NOW),
        AuthzDecision::Deny(Denial::RuleNotSatisfied)
    );
}

#[test]
fn a_serve_rule_reading_an_absent_label_denies() {
    let rule = serve_rule(r#"client.labels["tenant"] == "acme""#);

    assert_eq!(
        rule.authorize(&client("billing", &[]), &op(), &group("eu"), NOW),
        missing("tenant")
    );
}

#[test]
fn a_serve_rule_failing_at_runtime_denies() {
    let rule = ServeRule::compile_config(
        &compiler(),
        &expression("1 / (size(client.id) - size(client.id)) == 0"),
    )
    .unwrap();

    assert_eq!(
        rule.authorize(&anyone(), &op(), &group("eu"), NOW),
        failed("Division by zero of Int(1)")
    );
}

#[test]
fn a_serve_rule_cannot_reference_the_user() {
    assert_eq!(
        ServeRule::compile_config(&compiler(), &expression("has(user.subject)")).err(),
        Some(CompileError::UnknownVariable {
            name: "user".to_owned(),
        })
    );
}

#[test]
fn a_contract_serve_rule_is_probed() {
    assert_eq!(
        ServeRule::compile_contract(
            &compiler(),
            &expression("1 / (size(client.id) - size(client.id)) == 0")
        )
        .err(),
        Some(CompileError::ProbeFailed {
            message: "Division by zero of Int(1)".to_owned(),
            source: Box::new(EvaluationError::Failed {
                message: "Division by zero of Int(1)".to_owned(),
                source: EvaluationFailure::invalid_value("Division by zero of Int(1)"),
            }),
        })
    );
}

#[test]
fn a_serve_rule_keeps_its_source() {
    assert_eq!(serve_rule("false").source(), "false");
}

// authz.cancel

fn cancel_rule(source: &str) -> CancelRule {
    CancelRule::compile_contract(&compiler(), &expression(source)).unwrap()
}

#[test]
fn a_cancel_rule_reads_the_call_and_the_caller() {
    let rule = cancel_rule(r#"call.client_id == "billing" && caller.scope == "user:alice""#);

    assert_eq!(
        rule.authorize(
            &call("billing", ""),
            &caller("portal", "user:alice"),
            &op(),
            NOW
        ),
        AuthzDecision::Allow
    );
}

#[test]
fn a_cancel_rule_that_is_false_denies() {
    let rule = cancel_rule("caller.client.id == call.client_id");

    assert_eq!(
        rule.authorize(&call("billing", ""), &caller("portal", ""), &op(), NOW),
        AuthzDecision::Deny(Denial::RuleNotSatisfied)
    );
}

#[test]
fn a_cancel_rule_failing_at_runtime_denies() {
    let rule =
        CancelRule::compile_config(&compiler(), &expression("int(caller.scope) > 0")).unwrap();

    assert_eq!(
        rule.authorize(
            &call("billing", ""),
            &caller("billing", "user:alice"),
            &op(),
            NOW
        ),
        failed("Error executing function 'int': string parse error: invalid digit found in string")
    );
}

#[test]
fn a_cancel_rule_reading_an_absent_attribute_denies() {
    let rule = cancel_rule("caller.user.subject == call.user_subject");

    assert_eq!(
        rule.authorize(&call("billing", ""), &caller("billing", ""), &op(), NOW),
        missing("subject")
    );
}

#[test]
fn an_anonymous_caller_may_not_cancel_even_under_an_allow_all_rule() {
    let rule = cancel_rule("true");

    assert_eq!(
        rule.authorize(&call("", ""), &caller("", ""), &op(), NOW),
        AuthzDecision::Deny(Denial::AnonymousCaller)
    );
}

#[test]
fn a_caller_identified_only_by_its_scope_may_cancel_under_an_allow_all_rule() {
    let rule = cancel_rule("true");

    assert_eq!(
        rule.authorize(&call("billing", ""), &caller("", "tenant:acme"), &op(), NOW),
        AuthzDecision::Allow
    );
}

#[test]
fn a_cancel_rule_cannot_reference_the_request() {
    assert_eq!(
        CancelRule::compile_config(&compiler(), &expression("has(request.id)")).err(),
        Some(CompileError::UnknownVariable {
            name: "request".to_owned(),
        })
    );
}

#[test]
fn a_cancel_rule_keeps_its_source() {
    assert_eq!(cancel_rule("true").source(), "true");
}
