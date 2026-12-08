use std::time::Duration;

use ostrel_config::CelExpression;

use super::*;
use crate::cel::{AttributeValue, CelLimits, EvaluationFailure, ResultType};

fn compiler() -> CelCompiler {
    CelCompiler::new(CelLimits::new(4096, 100_000, Duration::from_hours(1)).unwrap())
}

fn built_in() -> TenantExpression {
    TenantExpression::compile(&compiler(), &TenancyConfig::default()).unwrap()
}

fn configured(source: &str) -> Result<TenantExpression, TenancyError> {
    TenantExpression::compile(
        &compiler(),
        &TenancyConfig {
            tenant: CelExpression::new(source),
        },
    )
}

fn client(labels: &[(&str, &str)]) -> ClientIdentity {
    ClientIdentity {
        id: "billing".to_owned(),
        labels: labels
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
    }
}

fn user(entries: &[(&str, AttributeValue)]) -> Attributes {
    entries
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect()
}

fn text(value: &str) -> AttributeValue {
    AttributeValue::String(value.to_owned())
}

#[test]
fn the_default_takes_the_user_tenant_over_the_client_label() {
    assert_eq!(
        built_in().resolve(
            &client(&[("tenant", "from-label")]),
            &user(&[("tenant", text("from-user"))])
        ),
        Ok("from-user".to_owned())
    );
}

#[test]
fn the_default_takes_the_user_tenant_without_a_client_label() {
    assert_eq!(
        built_in().resolve(&client(&[]), &user(&[("tenant", text("from-user"))])),
        Ok("from-user".to_owned())
    );
}

#[test]
fn the_default_falls_back_to_the_client_label_without_a_user_tenant() {
    assert_eq!(
        built_in().resolve(&client(&[("tenant", "from-label")]), &Attributes::default()),
        Ok("from-label".to_owned())
    );
}

#[test]
fn the_default_is_empty_without_a_user_tenant_or_client_label() {
    assert_eq!(
        built_in().resolve(&client(&[("team", "payments")]), &Attributes::default()),
        Ok(String::new())
    );
}

#[test]
fn a_configured_expression_replaces_the_default() {
    assert_eq!(
        configured(r#"client.labels["team"]"#).unwrap().resolve(
            &client(&[("team", "payments"), ("tenant", "acme")]),
            &Attributes::default()
        ),
        Ok("payments".to_owned())
    );
}

#[test]
fn a_missing_value_leaves_the_tenant_unresolved() {
    assert_eq!(
        configured("user.tenant")
            .unwrap()
            .resolve(&client(&[]), &Attributes::default()),
        Err(TenantUnresolved(EvaluationError::MissingValue {
            message: "No such key: tenant".to_owned(),
        }))
    );
}

#[test]
fn a_non_string_result_leaves_the_tenant_unresolved() {
    assert_eq!(
        configured("user.tenant")
            .unwrap()
            .resolve(&client(&[]), &user(&[("tenant", AttributeValue::Int(7))])),
        Err(TenantUnresolved(EvaluationError::UnexpectedResultType {
            expected: ResultType::String,
            found: "int".to_owned(),
        }))
    );
}

#[test]
fn a_runtime_failure_leaves_the_tenant_unresolved() {
    assert_eq!(
        configured("string(1 / (size(client.id) - size(client.id)))")
            .unwrap()
            .resolve(&client(&[]), &Attributes::default()),
        Err(TenantUnresolved(EvaluationError::Failed {
            message: "Division by zero of Int(1)".to_owned(),
            source: EvaluationFailure::invalid_value("Division by zero of Int(1)"),
        }))
    );
}

#[test]
fn a_tenant_expression_cannot_reference_the_request() {
    assert_eq!(
        configured("request.tenant").err(),
        Some(TenancyError(CompileError::UnknownVariable {
            name: "request".to_owned(),
        }))
    );
}

#[test]
fn a_tenant_expression_must_yield_a_string() {
    assert_eq!(
        configured("true").err(),
        Some(TenancyError(CompileError::ResultTypeMismatch {
            expected: ResultType::String,
            found: "bool".to_owned(),
        }))
    );
}

#[test]
fn tenancy_errors_name_the_config_key() {
    assert_eq!(
        TenancyError(CompileError::UnknownVariable {
            name: "request".to_owned(),
        })
        .to_string(),
        "tenancy.tenant: unknown variable `request`"
    );
}

#[test]
fn an_unresolved_tenant_says_why() {
    assert_eq!(
        TenantUnresolved(EvaluationError::MissingValue {
            message: "No such key: tenant".to_owned(),
        })
        .to_string(),
        "tenancy.tenant failed to evaluate: missing value: No such key: tenant"
    );
}
