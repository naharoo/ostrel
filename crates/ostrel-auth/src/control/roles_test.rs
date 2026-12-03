use ostrel_config::{CelExpression, ControlRoles};

use super::*;
use crate::cel::{AttributeValue, Attributes, CelCompiler, CelLimits, CompileError};
use crate::test_support::at;

fn compiler() -> CelCompiler {
    CelCompiler::new(CelLimits::try_from(&ostrel_config::CelLimitsConfig::default()).unwrap())
}

fn spec_roles() -> ControlRoles {
    ControlRoles {
        viewer: Some(CelExpression::new("has(control.email)")),
        operator: Some(CelExpression::new("'ostrel-operators' in control.groups")),
        admin: Some(CelExpression::new("'ostrel-admins' in control.groups")),
    }
}

fn rules(roles: &ControlRoles) -> ControlRoleRules {
    ControlRoleRules::compile(roles, &compiler()).unwrap()
}

fn control(email: Option<&str>, groups: Option<&[&str]>) -> Attributes {
    let mut control = Attributes::default();
    if let Some(email) = email {
        control.insert("email".to_owned(), AttributeValue::String(email.to_owned()));
    }
    if let Some(groups) = groups {
        control.insert(
            "groups".to_owned(),
            AttributeValue::StringList(groups.iter().map(|group| (*group).to_owned()).collect()),
        );
    }
    control
}

fn resolve(roles: &ControlRoles, control: &Attributes) -> Option<ControlRole> {
    rules(roles).resolve(control, at(1_800_000_000))
}

#[test]
fn an_admin_is_an_admin_whatever_else_it_holds() {
    assert_eq!(
        resolve(
            &spec_roles(),
            &control(
                Some("ann@acme.com"),
                Some(&["ostrel-operators", "ostrel-admins"])
            )
        ),
        Some(ControlRole::Admin)
    );
}

#[test]
fn an_operator_who_is_not_an_admin_is_an_operator() {
    assert_eq!(
        resolve(
            &spec_roles(),
            &control(Some("olga@acme.com"), Some(&["ostrel-operators"]))
        ),
        Some(ControlRole::Operator)
    );
}

#[test]
fn a_viewer_who_is_nothing_more_is_a_viewer() {
    assert_eq!(
        resolve(&spec_roles(), &control(Some("val@acme.com"), Some(&[]))),
        Some(ControlRole::Viewer)
    );
}

#[test]
fn a_principal_no_role_expression_grants_holds_no_role() {
    assert_eq!(
        resolve(&spec_roles(), &control(None, Some(&["team-orders"]))),
        None
    );
}

#[test]
fn a_role_whose_expression_fails_to_evaluate_is_not_held() {
    assert_eq!(
        resolve(&spec_roles(), &control(Some("ann@acme.com"), None)),
        Some(ControlRole::Viewer)
    );
}

#[test]
fn an_absent_role_is_held_by_nobody() {
    let roles = ControlRoles {
        viewer: None,
        operator: Some(CelExpression::new("true")),
        admin: None,
    };

    assert_eq!(
        (
            resolve(&roles, &control(None, None)),
            resolve(
                &ControlRoles::default(),
                &control(Some("ann@acme.com"), None)
            )
        ),
        (Some(ControlRole::Operator), None)
    );
}

#[test]
fn a_role_expression_that_does_not_compile_is_refused_with_its_role() {
    let roles = ControlRoles {
        admin: Some(CelExpression::new("claims.admin")),
        ..spec_roles()
    };

    assert_eq!(
        ControlRoleRules::compile(&roles, &compiler()).err(),
        Some(ControlRoleError {
            role: ControlRole::Admin,
            source: CompileError::UnknownVariable {
                name: "claims".to_owned(),
            },
        })
    );
}

#[test]
fn role_error_messages_name_the_config_key() {
    assert_eq!(
        ControlRoleError {
            role: ControlRole::Operator,
            source: CompileError::UnknownVariable {
                name: "claims".to_owned(),
            },
        }
        .to_string(),
        "auth.control.roles.operator does not compile: unknown variable `claims`"
    );
}
