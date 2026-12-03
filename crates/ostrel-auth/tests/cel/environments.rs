use ostrel_auth::cel::{AttributeValue, CelEnvironment, CompileError, RequestSchema, ResultType};

use crate::support::{compiler, place_order_schema};

const ALL_VARIABLES: [&str; 11] = [
    "claims", "client", "user", "tenant", "request", "op", "now", "group", "call", "caller",
    "control",
];

/// An expression of the environment's result type that references `variable` and nothing else.
fn referencing(environment: &CelEnvironment, variable: &str) -> String {
    match environment.result_type() {
        ResultType::Bool | ResultType::Attribute => format!("{variable} == {variable}"),
        ResultType::String => format!("{variable} == {variable} ? 'a' : 'b'"),
    }
}

fn compile(environment: CelEnvironment, source: &str) -> Result<(), CompileError> {
    match environment.result_type() {
        ResultType::Bool => compiler()
            .compile_config_expression::<bool>(environment, source)
            .map(drop),
        ResultType::String => compiler()
            .compile_config_expression::<String>(environment, source)
            .map(drop),
        ResultType::Attribute => compiler()
            .compile_config_expression::<AttributeValue>(environment, source)
            .map(drop),
    }
}

fn assert_accepts_exactly(environment: &CelEnvironment, accepted: &[&str]) {
    for variable in ALL_VARIABLES {
        let source = referencing(environment, variable);
        let result = compile(environment.clone(), &source);
        if accepted.contains(&variable) {
            assert_eq!(result, Ok(()), "{environment:?} must accept `{variable}`");
        } else if variable == "request" && *environment == CelEnvironment::Scope {
            assert_eq!(
                result,
                Err(CompileError::RequestInIdentityOnlyScope),
                "{environment:?}"
            );
        } else {
            assert_eq!(
                result,
                Err(CompileError::UnknownVariable {
                    name: variable.to_owned()
                }),
                "{environment:?} must reject `{variable}`"
            );
        }
    }
}

#[test]
fn attribute_mapping_accepts_only_claims() {
    assert_accepts_exactly(&CelEnvironment::AttributeMapping, &["claims"]);
}

#[test]
fn federation_condition_accepts_only_claims() {
    assert_accepts_exactly(&CelEnvironment::FederationCondition, &["claims"]);
}

#[test]
fn federation_client_id_accepts_only_claims() {
    assert_accepts_exactly(&CelEnvironment::FederationClientId, &["claims"]);
}

#[test]
fn tenant_accepts_only_client_and_user() {
    assert_accepts_exactly(&CelEnvironment::Tenant, &["client", "user"]);
}

#[test]
fn authz_call_accepts_identities_request_op_and_now() {
    assert_accepts_exactly(
        &CelEnvironment::AuthzCall(place_order_schema()),
        &["client", "user", "tenant", "request", "op", "now"],
    );
}

#[test]
fn group_target_accepts_identities_request_op_and_now() {
    assert_accepts_exactly(
        &CelEnvironment::GroupTarget(place_order_schema()),
        &["client", "user", "tenant", "request", "op", "now"],
    );
}

#[test]
fn quota_key_accepts_identities_request_op_and_now() {
    assert_accepts_exactly(
        &CelEnvironment::QuotaKey(place_order_schema()),
        &["client", "user", "tenant", "request", "op", "now"],
    );
}

#[test]
fn scope_accepts_identity_variables_only() {
    assert_accepts_exactly(&CelEnvironment::Scope, &["client", "user", "tenant", "op"]);
}

#[test]
fn scope_rejects_request_as_identity_only_violation() {
    assert_eq!(
        compile(CelEnvironment::Scope, "request.customer_id"),
        Err(CompileError::RequestInIdentityOnlyScope)
    );
}

#[test]
fn authz_serve_accepts_client_op_group_and_now() {
    assert_accepts_exactly(
        &CelEnvironment::AuthzServe,
        &["client", "op", "group", "now"],
    );
}

#[test]
fn authz_cancel_accepts_call_caller_op_and_now() {
    assert_accepts_exactly(
        &CelEnvironment::AuthzCancel,
        &["call", "caller", "op", "now"],
    );
}

#[test]
fn control_role_accepts_control_and_now() {
    assert_accepts_exactly(&CelEnvironment::ControlRole, &["control", "now"]);
}

#[test]
fn registry_ownership_accepts_control_and_now() {
    assert_accepts_exactly(&CelEnvironment::RegistryOwnership, &["control", "now"]);
}

#[test]
fn request_without_schema_is_rejected_when_referenced() {
    assert_eq!(
        compile(
            CelEnvironment::AuthzCall(RequestSchema::Unavailable),
            "request.customer_id == 'c'"
        ),
        Err(CompileError::RequestSchemaUnavailable)
    );
}

#[test]
fn request_without_schema_accepts_expressions_not_referencing_it() {
    assert_eq!(
        compile(
            CelEnvironment::AuthzCall(RequestSchema::Unavailable),
            "false"
        ),
        Ok(())
    );
}

#[test]
fn comprehension_variable_shadows_nothing_outside_its_macro() {
    assert_eq!(
        compile(
            CelEnvironment::AuthzServe,
            "['a'].exists(x, x == group) && x == 'a'"
        ),
        Err(CompileError::UnknownVariable {
            name: "x".to_owned()
        })
    );
}

#[test]
fn comprehension_variable_may_reuse_a_variable_name_of_another_environment() {
    assert_eq!(
        compile(
            CelEnvironment::AuthzServe,
            "['a'].exists(claims, claims == group)"
        ),
        Ok(())
    );
}

#[test]
fn type_names_are_not_variables() {
    assert_eq!(
        compile(CelEnvironment::AuthzServe, "type(group) == string"),
        Ok(())
    );
}

#[test]
fn unknown_field_of_a_structured_variable_is_rejected() {
    assert_eq!(
        compile(CelEnvironment::AuthzServe, "client.name == 'a'"),
        Err(CompileError::UnknownField {
            path: "client".to_owned(),
            field: "name".to_owned()
        })
    );
}

#[test]
fn every_documented_field_of_structured_variables_is_accepted() {
    let cases = [
        (
            CelEnvironment::AuthzServe,
            "client.id == '' && client.labels['team'] == ''",
        ),
        (
            CelEnvironment::AuthzServe,
            "op.id == '' && op.package == '' && op.service == '' && op.method == ''",
        ),
        (
            CelEnvironment::AuthzCancel,
            "call.id == '' && call.op == '' && call.tenant == '' && call.scope == '' && call.client_id == '' \
             && call.user_issuer == '' && call.user_subject == ''",
        ),
        (
            CelEnvironment::AuthzCancel,
            "caller.client.id == '' && caller.client.labels.team == '' && caller.user.roles == [] \
             && caller.tenant == '' && caller.scope == ''",
        ),
    ];
    for (environment, source) in cases {
        assert_eq!(compile(environment, source), Ok(()), "{source}");
    }
}

#[test]
fn bool_environment_rejects_a_string_result() {
    assert_eq!(
        compile(CelEnvironment::AuthzServe, "group"),
        Err(CompileError::ResultTypeMismatch {
            expected: ResultType::Bool,
            found: "string".to_owned()
        })
    );
}

#[test]
fn string_environment_rejects_a_bool_result() {
    assert_eq!(
        compile(CelEnvironment::Tenant, "has(user.tenant)"),
        Err(CompileError::ResultTypeMismatch {
            expected: ResultType::String,
            found: "bool".to_owned()
        })
    );
}

#[test]
fn attribute_environment_rejects_a_double_result() {
    assert_eq!(
        compile(CelEnvironment::AttributeMapping, "1.5"),
        Err(CompileError::ResultTypeMismatch {
            expected: ResultType::Attribute,
            found: "double".to_owned()
        })
    );
}

#[test]
fn attribute_environment_accepts_string_list_bool_and_int_results() {
    for source in ["'a'", "['a', 'b']", "true", "1", "claims.sub"] {
        assert_eq!(
            compile(CelEnvironment::AttributeMapping, source),
            Ok(()),
            "{source}"
        );
    }
}

#[test]
fn compiling_for_a_result_type_other_than_the_environments_is_rejected() {
    assert_eq!(
        compiler()
            .compile_config_expression::<String>(CelEnvironment::AuthzServe, "true")
            .map(drop),
        Err(CompileError::EnvironmentResultType {
            environment: ResultType::Bool,
            requested: ResultType::String
        })
    );
}

#[test]
fn syntax_errors_are_rejected() {
    assert!(matches!(
        compile(CelEnvironment::AuthzServe, "group =="),
        Err(CompileError::Syntax { .. })
    ));
}

#[test]
fn optional_syntax_is_rejected() {
    assert!(matches!(
        compile(CelEnvironment::AuthzServe, "client.?id == ''"),
        Err(CompileError::Syntax { .. })
    ));
}

#[test]
fn message_construction_is_rejected() {
    assert_eq!(
        compile(
            CelEnvironment::AuthzServe,
            "acme.orders.v1.Address{city: 'x'} == acme.orders.v1.Address{}"
        ),
        Err(CompileError::MessageConstruction {
            type_name: "acme.orders.v1.Address".to_owned()
        })
    );
}
