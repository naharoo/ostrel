use ostrel_auth::cel::{CelEnvironment, CompileError, EvaluationError, ResultType};

use crate::support::{compiler, place_order_schema};

fn contract_rule(source: &str) -> Result<(), CompileError> {
    compiler()
        .compile_contract_expression::<bool>(
            CelEnvironment::AuthzCall(place_order_schema()),
            source,
        )
        .map(drop)
}

#[test]
fn type_error_visible_only_by_evaluation_is_rejected_at_push() {
    assert!(matches!(
        contract_rule("request.quantity + request.customer_id == 1"),
        Err(CompileError::ProbeFailed { .. })
    ));
}

#[test]
fn the_same_type_error_is_not_probed_in_config_expressions() {
    assert!(
        compiler()
            .compile_config_expression::<bool>(
                CelEnvironment::AuthzCall(place_order_schema()),
                "request.quantity + request.customer_id == 1"
            )
            .is_ok()
    );
}

#[test]
fn absent_message_field_on_the_default_request_is_tolerated() {
    assert_eq!(contract_rule("request.shipping.city == 'Yerevan'"), Ok(()));
}

#[test]
fn absent_identity_attribute_is_tolerated() {
    assert_eq!(contract_rule("user.tenant == tenant"), Ok(()));
}

#[test]
fn index_into_an_empty_repeated_field_on_the_default_request_is_tolerated() {
    assert_eq!(contract_rule("request.items[0].sku == 'a'"), Ok(()));
}

#[test]
fn probe_rejects_a_result_of_the_wrong_type() {
    assert_eq!(
        compiler()
            .compile_contract_expression::<String>(
                CelEnvironment::QuotaKey(place_order_schema()),
                "dyn(request.quantity)"
            )
            .map(drop),
        Err(CompileError::ProbeFailed {
            message: "expected a string result, found int".to_owned(),
            source: EvaluationError::UnexpectedResultType {
                expected: ResultType::String,
                found: "int".to_owned(),
            },
        })
    );
}

#[test]
fn every_contract_environment_compiles_as_a_contract_expression() {
    let compiler = compiler();
    assert!(
        compiler
            .compile_contract_expression::<bool>(
                CelEnvironment::AuthzCall(place_order_schema()),
                "true"
            )
            .is_ok()
    );
    assert!(
        compiler
            .compile_contract_expression::<bool>(CelEnvironment::AuthzServe, "group == 'g'")
            .is_ok()
    );
    assert!(
        compiler
            .compile_contract_expression::<bool>(
                CelEnvironment::AuthzCancel,
                "call.scope == caller.scope"
            )
            .is_ok()
    );
    assert!(
        compiler
            .compile_contract_expression::<String>(CelEnvironment::Scope, "client.id")
            .is_ok()
    );
    assert!(
        compiler
            .compile_contract_expression::<String>(
                CelEnvironment::GroupTarget(place_order_schema()),
                "'tenant-' + tenant"
            )
            .is_ok()
    );
    assert!(
        compiler
            .compile_contract_expression::<String>(
                CelEnvironment::QuotaKey(place_order_schema()),
                "tenant"
            )
            .is_ok()
    );
}

#[test]
fn config_only_environments_are_not_contract_environments() {
    let compiler = compiler();
    for environment in [CelEnvironment::Tenant, CelEnvironment::FederationClientId] {
        assert_eq!(
            compiler
                .compile_contract_expression::<String>(environment.clone(), "'x'")
                .map(drop),
            Err(CompileError::NotAContractEnvironment { environment })
        );
    }
    for environment in [
        CelEnvironment::FederationCondition,
        CelEnvironment::ControlRole,
        CelEnvironment::RegistryOwnership,
    ] {
        assert_eq!(
            compiler
                .compile_contract_expression::<bool>(environment.clone(), "true")
                .map(drop),
            Err(CompileError::NotAContractEnvironment { environment })
        );
    }
}

#[test]
fn contract_compile_checks_statically_before_probing() {
    assert_eq!(
        contract_rule("request.nope == 1"),
        Err(CompileError::UnknownField {
            path: "request".to_owned(),
            field: "nope".to_owned()
        })
    );
    assert_eq!(
        compiler()
            .compile_contract_expression::<bool>(CelEnvironment::AuthzServe, "group")
            .map(drop),
        Err(CompileError::ResultTypeMismatch {
            expected: ResultType::Bool,
            found: "string".to_owned()
        })
    );
}
