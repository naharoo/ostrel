use super::super::test_support::order;
use super::*;

fn call_environments() -> [CelEnvironment; 3] {
    [
        CelEnvironment::AuthzCall(RequestSchema::Unavailable),
        CelEnvironment::GroupTarget(RequestSchema::Unavailable),
        CelEnvironment::QuotaKey(RequestSchema::Unavailable),
    ]
}

#[test]
fn claims_environments_see_only_claims() {
    for environment in [
        CelEnvironment::AttributeMapping,
        CelEnvironment::FederationCondition,
        CelEnvironment::FederationClientId,
    ] {
        assert_eq!(
            environment.variable_set(),
            VariableSet::Claims,
            "{environment:?}"
        );
    }
    assert_eq!(VariableSet::Claims.variables(), [Variable::Claims]);
}

#[test]
fn tenant_expression_sees_client_and_user() {
    assert_eq!(CelEnvironment::Tenant.variable_set(), VariableSet::Tenancy);
    assert_eq!(
        VariableSet::Tenancy.variables(),
        [Variable::Client, Variable::User]
    );
}

#[test]
fn call_environments_see_the_request() {
    for environment in call_environments() {
        assert_eq!(
            environment.variable_set(),
            VariableSet::Call,
            "{environment:?}"
        );
    }
    assert_eq!(
        VariableSet::Call.variables(),
        [
            Variable::Client,
            Variable::User,
            Variable::Tenant,
            Variable::Request,
            Variable::Op,
            Variable::Now,
        ]
    );
}

#[test]
fn scope_sees_identity_variables_only() {
    assert_eq!(CelEnvironment::Scope.variable_set(), VariableSet::Scope);
    assert_eq!(
        VariableSet::Scope.variables(),
        [
            Variable::Client,
            Variable::User,
            Variable::Tenant,
            Variable::Op
        ]
    );
}

#[test]
fn serve_sees_client_op_group_and_now() {
    assert_eq!(
        CelEnvironment::AuthzServe.variable_set(),
        VariableSet::Serve
    );
    assert_eq!(
        VariableSet::Serve.variables(),
        [
            Variable::Client,
            Variable::Op,
            Variable::Group,
            Variable::Now
        ]
    );
}

#[test]
fn cancel_sees_call_caller_op_and_now() {
    assert_eq!(
        CelEnvironment::AuthzCancel.variable_set(),
        VariableSet::Cancel
    );
    assert_eq!(
        VariableSet::Cancel.variables(),
        [
            Variable::Call,
            Variable::Caller,
            Variable::Op,
            Variable::Now
        ]
    );
}

#[test]
fn control_environments_see_control_and_now() {
    for environment in [
        CelEnvironment::ControlRole,
        CelEnvironment::RegistryOwnership,
    ] {
        assert_eq!(
            environment.variable_set(),
            VariableSet::Control,
            "{environment:?}"
        );
    }
    assert_eq!(
        VariableSet::Control.variables(),
        [Variable::Control, Variable::Now]
    );
}

#[test]
fn variables_are_named_as_in_cel() {
    let names = [
        (Variable::Claims, "claims"),
        (Variable::Client, "client"),
        (Variable::User, "user"),
        (Variable::Tenant, "tenant"),
        (Variable::Request, "request"),
        (Variable::Op, "op"),
        (Variable::Now, "now"),
        (Variable::Group, "group"),
        (Variable::Call, "call"),
        (Variable::Caller, "caller"),
        (Variable::Control, "control"),
    ];
    for (variable, name) in names {
        assert_eq!(variable.name(), name);
    }
}

#[test]
fn variable_named_finds_a_variable_of_the_set() {
    assert_eq!(
        VariableSet::Call.variable_named("request"),
        Some(Variable::Request)
    );
    assert_eq!(
        VariableSet::Cancel.variable_named("caller"),
        Some(Variable::Caller)
    );
}

#[test]
fn variable_named_ignores_variables_of_other_sets() {
    assert_eq!(VariableSet::Scope.variable_named("request"), None);
    assert_eq!(VariableSet::Claims.variable_named("client"), None);
    assert_eq!(VariableSet::Serve.variable_named("tenant"), None);
}

#[test]
fn variable_named_is_case_sensitive_and_rejects_empty() {
    assert_eq!(VariableSet::Call.variable_named("Request"), None);
    assert_eq!(VariableSet::Call.variable_named(""), None);
}

#[test]
fn attribute_mapping_yields_attribute_values() {
    assert_eq!(
        CelEnvironment::AttributeMapping.result_type(),
        ResultType::Attribute
    );
}

#[test]
fn string_environments_yield_strings() {
    for environment in [
        CelEnvironment::FederationClientId,
        CelEnvironment::Tenant,
        CelEnvironment::GroupTarget(RequestSchema::Unavailable),
        CelEnvironment::QuotaKey(RequestSchema::Unavailable),
        CelEnvironment::Scope,
    ] {
        assert_eq!(
            environment.result_type(),
            ResultType::String,
            "{environment:?}"
        );
    }
}

#[test]
fn rule_environments_yield_bools() {
    for environment in [
        CelEnvironment::FederationCondition,
        CelEnvironment::AuthzCall(RequestSchema::Unavailable),
        CelEnvironment::AuthzServe,
        CelEnvironment::AuthzCancel,
        CelEnvironment::ControlRole,
        CelEnvironment::RegistryOwnership,
    ] {
        assert_eq!(
            environment.result_type(),
            ResultType::Bool,
            "{environment:?}"
        );
    }
}

#[test]
fn authorization_rule_errors_deny() {
    for environment in [
        CelEnvironment::AuthzCall(RequestSchema::Unavailable),
        CelEnvironment::AuthzServe,
        CelEnvironment::AuthzCancel,
        CelEnvironment::ControlRole,
        CelEnvironment::RegistryOwnership,
    ] {
        assert_eq!(
            environment.evaluation_failure_effect(),
            EvaluationFailureEffect::Deny,
            "{environment:?}"
        );
    }
}

#[test]
fn scope_target_quota_key_and_tenant_errors_reject_with_invalid_argument() {
    for environment in [
        CelEnvironment::Tenant,
        CelEnvironment::GroupTarget(RequestSchema::Unavailable),
        CelEnvironment::QuotaKey(RequestSchema::Unavailable),
        CelEnvironment::Scope,
    ] {
        assert_eq!(
            environment.evaluation_failure_effect(),
            EvaluationFailureEffect::RejectInvalidArgument,
            "{environment:?}"
        );
    }
}

#[test]
fn attribute_mapping_errors_leave_the_attribute_absent() {
    assert_eq!(
        CelEnvironment::AttributeMapping.evaluation_failure_effect(),
        EvaluationFailureEffect::AttributeAbsent
    );
}

#[test]
fn federation_errors_refuse_the_client_assertion() {
    for environment in [
        CelEnvironment::FederationCondition,
        CelEnvironment::FederationClientId,
    ] {
        assert_eq!(
            environment.evaluation_failure_effect(),
            EvaluationFailureEffect::RejectClientAssertion,
            "{environment:?}"
        );
    }
}

#[test]
fn op_option_expressions_can_come_from_a_contract() {
    for environment in [
        CelEnvironment::AuthzCall(RequestSchema::Unavailable),
        CelEnvironment::GroupTarget(RequestSchema::Unavailable),
        CelEnvironment::QuotaKey(RequestSchema::Unavailable),
        CelEnvironment::Scope,
        CelEnvironment::AuthzServe,
        CelEnvironment::AuthzCancel,
    ] {
        assert!(environment.is_contract_environment(), "{environment:?}");
    }
}

#[test]
fn issuer_tenancy_and_control_plane_expressions_cannot_come_from_a_contract() {
    for environment in [
        CelEnvironment::AttributeMapping,
        CelEnvironment::FederationCondition,
        CelEnvironment::FederationClientId,
        CelEnvironment::Tenant,
        CelEnvironment::ControlRole,
        CelEnvironment::RegistryOwnership,
    ] {
        assert!(!environment.is_contract_environment(), "{environment:?}");
    }
}

#[test]
fn call_environments_carry_their_request_schema() {
    let schema = RequestSchema::Message(order());
    for environment in [
        CelEnvironment::AuthzCall(schema.clone()),
        CelEnvironment::GroupTarget(schema.clone()),
        CelEnvironment::QuotaKey(schema.clone()),
    ] {
        assert_eq!(
            environment.request_schema(),
            Some(&schema),
            "{environment:?}"
        );
    }
    for environment in call_environments() {
        assert_eq!(
            environment.request_schema(),
            Some(&RequestSchema::Unavailable),
            "{environment:?}"
        );
    }
}

#[test]
fn environments_without_request_have_no_request_schema() {
    for environment in [
        CelEnvironment::AttributeMapping,
        CelEnvironment::FederationCondition,
        CelEnvironment::FederationClientId,
        CelEnvironment::Tenant,
        CelEnvironment::Scope,
        CelEnvironment::AuthzServe,
        CelEnvironment::AuthzCancel,
        CelEnvironment::ControlRole,
        CelEnvironment::RegistryOwnership,
    ] {
        assert_eq!(environment.request_schema(), None, "{environment:?}");
    }
}

#[test]
fn result_types_display_as_their_names() {
    assert_eq!(ResultType::Bool.to_string(), "bool");
    assert_eq!(ResultType::String.to_string(), "string");
    assert_eq!(ResultType::Attribute.to_string(), "attribute");
}
