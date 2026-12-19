use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use cel::common::types::CelStruct;
use cel::objects::Opaque;
use chrono::TimeDelta;
use ostrel_gateway_proto::identifiers::{CallId, GroupName, OpId};
use prost_reflect::Value as FieldValue;

use super::super::environment::VariableSet;
use super::super::identity::CallIdentity;
use super::super::test_support::{empty, order, parse, scalars};
use super::*;

const SECOND: Duration = Duration::from_secs(1);

/// An evaluation budget no evaluation of a test reaches, so a stalled test process cannot time one out.
const OUT_OF_REACH: Duration = Duration::from_hours(1);
const ONE_SECOND_AFTER_EPOCH: &str = "timestamp('1970-01-01T00:00:01Z')";

fn compiler_with(
    max_expression_length: usize,
    max_cost: u64,
    eval_timeout: Duration,
) -> CelCompiler {
    CelCompiler::new(CelLimits::new(max_expression_length, max_cost, eval_timeout).unwrap())
}

fn compiler() -> CelCompiler {
    compiler_with(4096, 100_000, OUT_OF_REACH)
}

fn order_call() -> CelEnvironment {
    CelEnvironment::AuthzCall(RequestSchema::Message(order()))
}

fn single_pass_cost(source: &str) -> u64 {
    CostEstimate::of(&parse(source)).single_pass
}

fn config<T: ExpressionResult>(
    environment: CelEnvironment,
    source: &str,
) -> Result<CompiledExpression<T>, CompileError> {
    compiler().compile_config_expression(environment, source)
}

fn contract<T: ExpressionResult>(
    environment: CelEnvironment,
    source: &str,
) -> Result<CompiledExpression<T>, CompileError> {
    compiler().compile_contract_expression(environment, source)
}

fn compile_error<T: ExpressionResult>(
    compiled: Result<CompiledExpression<T>, CompileError>,
) -> Option<CompileError> {
    compiled.err()
}

/// Identities with a value in every field, so an expression can tell them from the probe's empty ones.
struct Identities {
    claims: Claims,
    client: ClientIdentity,
    user: Attributes,
    request: DynamicMessage,
    op: OpId,
    group: GroupName,
    call: CallIdentity,
    caller: CallerIdentity,
    now: SystemTime,
}

impl Identities {
    fn new() -> Self {
        let mut claims = serde_json::Map::new();
        claims.insert("sub".to_owned(), serde_json::json!("alice"));
        let client = ClientIdentity {
            id: "billing".to_owned(),
            labels: BTreeMap::from([("team".to_owned(), "finance".to_owned())]),
        };
        let user: Attributes = [
            ("sub".to_owned(), AttributeValue::String("alice".to_owned())),
            (
                "tenant".to_owned(),
                AttributeValue::String("acme".to_owned()),
            ),
        ]
        .into_iter()
        .collect();
        let mut request = empty(order());
        request.set_field_by_name("id", FieldValue::String("o-1".to_owned()));
        let op: OpId = "acme.orders.v1.Orders/PlaceOrder".parse().unwrap();
        let call = CallIdentity {
            id: CallId::generate(),
            op: op.clone(),
            tenant: "acme".to_owned(),
            scope: "user:alice".to_owned(),
            client_id: "billing".to_owned(),
            user_issuer: "https://idp".to_owned(),
            user_subject: "alice".to_owned(),
        };
        let caller = CallerIdentity {
            client: client.clone(),
            user: user.clone(),
            tenant: "acme".to_owned(),
            scope: "user:alice".to_owned(),
        };
        Self {
            claims: Claims::new(claims),
            client,
            user,
            request,
            op,
            group: "orders".parse().unwrap(),
            call,
            caller,
            now: SystemTime::UNIX_EPOCH + SECOND,
        }
    }

    fn claims(&self) -> Variables<'_> {
        Variables::Claims {
            claims: &self.claims,
        }
    }

    fn tenancy(&self) -> Variables<'_> {
        Variables::Tenancy {
            client: &self.client,
            user: &self.user,
        }
    }

    fn call_with<'a>(&'a self, request: &'a DynamicMessage) -> Variables<'a> {
        Variables::Call {
            client: &self.client,
            user: &self.user,
            tenant: "acme",
            request,
            op: &self.op,
            now: self.now,
        }
    }

    fn call(&self) -> Variables<'_> {
        self.call_with(&self.request)
    }

    fn scope(&self) -> Variables<'_> {
        Variables::Scope {
            client: &self.client,
            user: &self.user,
            tenant: "acme",
            op: &self.op,
        }
    }

    fn serve(&self) -> Variables<'_> {
        Variables::Serve {
            client: &self.client,
            op: &self.op,
            group: &self.group,
            now: self.now,
        }
    }

    fn cancel(&self) -> Variables<'_> {
        Variables::Cancel {
            call: &self.call,
            caller: &self.caller,
            op: &self.op,
            now: self.now,
        }
    }

    fn control(&self) -> Variables<'_> {
        Variables::Control {
            control: &self.user,
            now: self.now,
        }
    }
}

fn call_rule(source: &str) -> CompiledExpression<bool> {
    config(order_call(), source).unwrap()
}

// Compilation

#[test]
fn requested_result_must_be_the_environment_result_type() {
    assert_eq!(
        compile_error(config::<String>(CelEnvironment::AuthzServe, "true")),
        Some(CompileError::EnvironmentResultType {
            environment: ResultType::Bool,
            requested: ResultType::String,
        })
    );
    assert_eq!(
        compile_error(config::<bool>(CelEnvironment::AttributeMapping, "true")),
        Some(CompileError::EnvironmentResultType {
            environment: ResultType::Attribute,
            requested: ResultType::Bool,
        })
    );
    assert_eq!(
        compile_error(config::<AttributeValue>(CelEnvironment::Scope, "'a'")),
        Some(CompileError::EnvironmentResultType {
            environment: ResultType::String,
            requested: ResultType::Attribute,
        })
    );
}

#[test]
fn expression_at_the_length_limit_compiles() {
    let compiled = compiler_with(4, 100, OUT_OF_REACH)
        .compile_config_expression::<bool>(CelEnvironment::AuthzServe, "true");

    let compiled = compiled.unwrap();
    assert_eq!(compiled.source(), "true");
    assert_eq!(compiled.environment(), &CelEnvironment::AuthzServe);
}

#[test]
fn expression_over_the_length_limit_is_rejected_before_parsing() {
    let compiler = compiler_with(4, 100, OUT_OF_REACH);

    assert_eq!(
        compile_error(
            compiler.compile_config_expression::<bool>(CelEnvironment::AuthzServe, "false")
        ),
        Some(CompileError::ExpressionTooLong {
            length: 5,
            limit: 4
        })
    );
    assert_eq!(
        compile_error(
            compiler.compile_config_expression::<bool>(CelEnvironment::AuthzServe, "(((((")
        ),
        Some(CompileError::ExpressionTooLong {
            length: 5,
            limit: 4
        })
    );
}

#[test]
fn expression_length_is_counted_in_bytes() {
    assert_eq!(
        compile_error(
            compiler_with(3, 100, OUT_OF_REACH)
                .compile_config_expression::<String>(CelEnvironment::Scope, "'é'")
        ),
        Some(CompileError::ExpressionTooLong {
            length: 4,
            limit: 3
        })
    );
}

#[test]
fn unparsable_expression_is_a_syntax_error() {
    assert!(matches!(
        compile_error(config::<bool>(CelEnvironment::AuthzServe, "1 +")),
        Some(CompileError::Syntax { .. })
    ));
}

#[test]
fn optional_syntax_is_a_syntax_error() {
    for source in ["user.?x", "user[?'x']", "[?user.x]", "{?'a': user.x}"] {
        assert!(
            matches!(
                compile_error(config::<String>(CelEnvironment::Tenant, source)),
                Some(CompileError::Syntax { .. })
            ),
            "{source}"
        );
    }
}

#[test]
fn checker_errors_reject_the_expression() {
    assert_eq!(
        compile_error(config::<bool>(order_call(), "request.nope == 1")),
        Some(CompileError::UnknownField {
            path: "request".to_owned(),
            field: "nope".to_owned(),
        })
    );
}

#[test]
fn result_that_cannot_be_of_the_environment_type_is_rejected() {
    assert_eq!(
        compile_error(config::<bool>(CelEnvironment::AuthzServe, "1")),
        Some(CompileError::ResultTypeMismatch {
            expected: ResultType::Bool,
            found: "int".to_owned(),
        })
    );
    assert_eq!(
        compile_error(config::<String>(CelEnvironment::Scope, "true")),
        Some(CompileError::ResultTypeMismatch {
            expected: ResultType::String,
            found: "bool".to_owned(),
        })
    );
    assert_eq!(
        compile_error(config::<AttributeValue>(
            CelEnvironment::AttributeMapping,
            "[1]"
        )),
        Some(CompileError::ResultTypeMismatch {
            expected: ResultType::Attribute,
            found: "list".to_owned(),
        })
    );
}

#[test]
fn dyn_result_compiles_in_every_result_type() {
    assert_eq!(
        config::<bool>(CelEnvironment::AuthzServe, "dyn(1)")
            .unwrap()
            .source(),
        "dyn(1)"
    );
    assert_eq!(
        config::<String>(CelEnvironment::Scope, "dyn(1)")
            .unwrap()
            .source(),
        "dyn(1)"
    );
    assert_eq!(
        config::<AttributeValue>(CelEnvironment::AttributeMapping, "claims.x")
            .unwrap()
            .source(),
        "claims.x"
    );
}

#[test]
fn single_pass_cost_at_the_limit_compiles() {
    let compiler = compiler_with(4096, single_pass_cost("1 < 2"), OUT_OF_REACH);

    assert_eq!(
        compiler
            .compile_config_expression::<bool>(CelEnvironment::AuthzServe, "1 < 2")
            .unwrap()
            .source(),
        "1 < 2"
    );
}

#[test]
fn single_pass_cost_over_the_limit_is_rejected() {
    let cost = single_pass_cost("1 < 2");
    let compiler = compiler_with(4096, cost - 1, OUT_OF_REACH);

    assert_eq!(
        compile_error(
            compiler.compile_config_expression::<bool>(CelEnvironment::AuthzServe, "1 < 2")
        ),
        Some(CompileError::CostLimitExceeded {
            estimated: cost,
            limit: cost - 1,
        })
    );
}

// Contract expressions and the default-request probe

#[test]
fn environments_outside_contracts_are_rejected_as_contract_expressions() {
    assert_eq!(
        compile_error(contract::<String>(CelEnvironment::Tenant, "''")),
        Some(CompileError::NotAContractEnvironment {
            environment: CelEnvironment::Tenant
        })
    );
    for environment in [
        CelEnvironment::FederationCondition,
        CelEnvironment::ControlRole,
        CelEnvironment::RegistryOwnership,
    ] {
        assert_eq!(
            compile_error(contract::<bool>(environment.clone(), "true")),
            Some(CompileError::NotAContractEnvironment { environment })
        );
    }
    assert_eq!(
        compile_error(contract::<String>(CelEnvironment::FederationClientId, "''")),
        Some(CompileError::NotAContractEnvironment {
            environment: CelEnvironment::FederationClientId
        })
    );
    assert_eq!(
        compile_error(contract::<AttributeValue>(
            CelEnvironment::AttributeMapping,
            "''"
        )),
        Some(CompileError::NotAContractEnvironment {
            environment: CelEnvironment::AttributeMapping
        })
    );
}

#[test]
fn contract_expression_is_checked_before_it_is_probed() {
    assert_eq!(
        compile_error(contract::<bool>(order_call(), "nope")),
        Some(CompileError::UnknownVariable {
            name: "nope".to_owned()
        })
    );
}

#[test]
fn probe_tolerates_missing_values() {
    for source in [
        "user.role == 'admin'",
        "client.labels['team'] == 'orders'",
        "request.address.city == 'Yerevan'",
        "request.coupon == 'SALE'",
        "request.labels[0] == 'a'",
    ] {
        let compiled = contract::<bool>(order_call(), source).unwrap();
        assert_eq!(compiled.source(), source);
        assert_eq!(compiled.environment(), &order_call());
    }
}

#[test]
fn probe_rejects_any_other_evaluation_error_with_its_message() {
    let source = "10 / size(request.labels) > 1";
    let request = empty(order());
    let Err(EvaluationError::Failed { message, .. }) = config::<bool>(order_call(), source)
        .unwrap()
        .evaluate(&Identities::new().call_with(&request))
    else {
        panic!("dividing by the default request's empty list must fail");
    };

    assert_eq!(
        compile_error(contract::<bool>(order_call(), source)),
        Some(CompileError::ProbeFailed {
            message: message.clone(),
            source: Box::new(EvaluationError::Failed {
                message: message.clone(),
                source: EvaluationFailure::invalid_value(message),
            }),
        })
    );
}

#[test]
fn probe_rejects_a_result_of_the_wrong_type() {
    assert_eq!(
        compile_error(contract::<bool>(CelEnvironment::AuthzServe, "dyn(group)")),
        Some(CompileError::ProbeFailed {
            message: "expected a bool result, found string".to_owned(),
            source: Box::new(EvaluationError::UnexpectedResultType {
                expected: ResultType::Bool,
                found: "string".to_owned(),
            }),
        })
    );
}

#[test]
fn probe_rejects_an_expression_whose_iterations_exceed_the_cost_limit() {
    let source = "[1, 2].all(x, x > 0)";
    let compiler = compiler_with(4096, single_pass_cost(source), OUT_OF_REACH);

    assert_eq!(
        compiler
            .compile_config_expression::<bool>(CelEnvironment::AuthzServe, source)
            .unwrap()
            .source(),
        source
    );
    assert_eq!(
        compile_error(
            compiler.compile_contract_expression::<bool>(CelEnvironment::AuthzServe, source)
        ),
        Some(CompileError::ProbeFailed {
            message: format!(
                "evaluation cost went over auth.cel.max_cost {}",
                single_pass_cost(source)
            ),
            source: Box::new(EvaluationError::CostLimitExceeded {
                limit: compiler.limits.max_cost(),
            }),
        })
    );
}

#[test]
fn probe_rejects_a_contract_expression_valid_only_for_non_empty_identities() {
    let source = "int(client.id) > 0";

    assert_eq!(
        config::<bool>(CelEnvironment::AuthzServe, source)
            .unwrap()
            .source(),
        source
    );
    assert!(matches!(
        compile_error(contract::<bool>(CelEnvironment::AuthzServe, source)),
        Some(CompileError::ProbeFailed { .. })
    ));
}

/// Fails the probe unless `condition` holds on the probe's values: `||` absorbs the division error only when its
/// left side is true.
fn holds_in_probe(condition: &str) -> String {
    format!("({condition}) || 1 / 0 == 0")
}

#[test]
fn probe_binds_a_default_request_and_empty_call_identities() {
    let source = holds_in_probe(
        "request.id == '' && !has(request.address) && size(request.labels) == 0 \
         && client.id == '' && size(client.labels) == 0 && size(user) == 0 && tenant == '' \
         && op.id == '' && op.package == '' && op.service == '' && op.method == '' \
         && now == timestamp('1970-01-01T00:00:00Z')",
    );

    assert_eq!(
        contract::<bool>(order_call(), &source).unwrap().source(),
        source
    );
}

#[test]
fn probe_binds_an_empty_group() {
    let source = holds_in_probe("group == ''");
    assert_eq!(
        contract::<bool>(CelEnvironment::AuthzServe, &source)
            .unwrap()
            .source(),
        source
    );
}

#[test]
fn probe_binds_an_empty_call_and_caller() {
    let source = holds_in_probe(
        "call.id == '' && call.op == '' && call.tenant == '' && call.scope == '' && call.client_id == '' \
         && call.user_issuer == '' && call.user_subject == '' \
         && caller.client.id == '' && size(caller.user) == 0 && caller.tenant == '' && caller.scope == ''",
    );

    assert_eq!(
        contract::<bool>(CelEnvironment::AuthzCancel, &source)
            .unwrap()
            .source(),
        source
    );
}

#[test]
fn probe_of_a_scope_expression_binds_no_request() {
    let source = "tenant == '' ? 'anonymous' : string(1 / 0)";
    assert_eq!(
        contract::<String>(CelEnvironment::Scope, source)
            .unwrap()
            .source(),
        source
    );
}

#[test]
fn probe_fails_when_its_condition_does_not_hold() {
    assert!(matches!(
        compile_error(contract::<bool>(
            CelEnvironment::AuthzServe,
            &holds_in_probe("group == 'orders'")
        )),
        Some(CompileError::ProbeFailed { .. })
    ));
}

// Evaluation

#[test]
fn compiled_expression_keeps_its_environment_and_source() {
    let compiled = config::<bool>(CelEnvironment::AuthzServe, "true").unwrap();

    assert_eq!(compiled.environment(), &CelEnvironment::AuthzServe);
    assert_eq!(compiled.source(), "true");
}

#[test]
fn variables_of_another_environment_are_rejected() {
    let identities = Identities::new();

    assert_eq!(
        config::<bool>(CelEnvironment::AuthzServe, "true")
            .unwrap()
            .evaluate(&identities.scope()),
        Err(EvaluationError::VariablesMismatch {
            expected: VariableSet::Serve,
            provided: VariableSet::Scope,
        })
    );
}

#[test]
fn request_of_another_message_type_is_rejected() {
    let identities = Identities::new();
    let request = empty(scalars());

    assert_eq!(
        config::<bool>(order_call(), "true")
            .unwrap()
            .evaluate(&identities.call_with(&request)),
        Err(EvaluationError::RequestTypeMismatch {
            expected: "ostrel.test.v1.Order".to_owned(),
            provided: "ostrel.test.v1.Scalars".to_owned(),
        })
    );
}

#[test]
fn request_of_any_type_is_ignored_without_a_request_schema() {
    let identities = Identities::new();
    let request = empty(scalars());

    assert_eq!(
        config::<bool>(
            CelEnvironment::AuthzCall(RequestSchema::Unavailable),
            "tenant == 'acme'"
        )
        .unwrap()
        .evaluate(&identities.call_with(&request)),
        Ok(true)
    );
}

#[test]
fn claims_are_bound() {
    let identities = Identities::new();

    assert_eq!(
        config::<AttributeValue>(CelEnvironment::AttributeMapping, "claims.sub")
            .unwrap()
            .evaluate(&identities.claims()),
        Ok(AttributeValue::String("alice".to_owned()))
    );
}

#[test]
fn tenancy_variables_are_bound() {
    let identities = Identities::new();

    assert_eq!(
        config::<String>(
            CelEnvironment::Tenant,
            "client.id + '|' + client.labels.team + '|' + user.tenant"
        )
        .unwrap()
        .evaluate(&identities.tenancy()),
        Ok("billing|finance|acme".to_owned())
    );
}

#[test]
fn call_variables_are_bound() {
    let source = format!(
        "client.id == 'billing' && user.sub == 'alice' && tenant == 'acme' && request.id == 'o-1' \
         && op.method == 'PlaceOrder' && now == {ONE_SECOND_AFTER_EPOCH}"
    );

    assert_eq!(
        call_rule(&source).evaluate(&Identities::new().call()),
        Ok(true)
    );
}

#[test]
fn scope_variables_are_bound() {
    let identities = Identities::new();

    assert_eq!(
        config::<String>(
            CelEnvironment::Scope,
            "client.id + '|' + user.sub + '|' + tenant + '|' + op.service"
        )
        .unwrap()
        .evaluate(&identities.scope()),
        Ok("billing|alice|acme|Orders".to_owned())
    );
}

#[test]
fn serve_variables_are_bound() {
    let identities = Identities::new();
    let source = format!(
        "client.id == 'billing' && op.id == 'acme.orders.v1.Orders/PlaceOrder' && group == 'orders' \
         && now == {ONE_SECOND_AFTER_EPOCH}"
    );

    assert_eq!(
        config::<bool>(CelEnvironment::AuthzServe, &source)
            .unwrap()
            .evaluate(&identities.serve()),
        Ok(true)
    );
}

#[test]
fn cancel_variables_are_bound() {
    let identities = Identities::new();
    let source = format!(
        "call.scope == caller.scope && call.client_id == caller.client.id && caller.user.sub == 'alice' \
         && caller.tenant == 'acme' && call.op == 'acme.orders.v1.Orders/PlaceOrder' && op.package == 'acme.orders.v1' \
         && now == {ONE_SECOND_AFTER_EPOCH}"
    );

    assert_eq!(
        config::<bool>(CelEnvironment::AuthzCancel, &source)
            .unwrap()
            .evaluate(&identities.cancel()),
        Ok(true)
    );
}

#[test]
fn control_variables_are_bound() {
    let identities = Identities::new();
    let source = format!("control.sub == 'alice' && now == {ONE_SECOND_AFTER_EPOCH}");

    assert_eq!(
        config::<bool>(CelEnvironment::ControlRole, &source)
            .unwrap()
            .evaluate(&identities.control()),
        Ok(true)
    );
}

#[test]
fn absent_map_key_is_a_missing_value() {
    assert!(matches!(
        call_rule("user.role == 'admin'").evaluate(&Identities::new().call()),
        Err(EvaluationError::MissingValue { .. })
    ));
}

#[test]
fn list_index_past_the_end_is_a_missing_value() {
    assert!(matches!(
        call_rule("request.labels[1] == 'a'").evaluate(&Identities::new().call()),
        Err(EvaluationError::MissingValue { .. })
    ));
}

#[test]
fn other_runtime_errors_fail_the_evaluation() {
    assert!(matches!(
        call_rule("1 / 0 == 0").evaluate(&Identities::new().call()),
        Err(EvaluationError::Failed { .. })
    ));
    assert!(matches!(
        call_rule("int(tenant) > 0").evaluate(&Identities::new().call()),
        Err(EvaluationError::Failed { .. })
    ));
}

#[test]
fn an_evaluation_failure_keeps_its_cause() {
    let error = call_rule("1 / 0 == 0")
        .evaluate(&Identities::new().call())
        .unwrap_err();

    let EvaluationError::Failed { source, .. } = &error else {
        panic!("dividing by zero must fail the evaluation");
    };
    assert!(matches!(source, EvaluationFailure::Execution(_)));
    assert!(std::error::Error::source(source).is_some());

    assert!(
        std::error::Error::source(&EvaluationFailure::invalid_value("a value out of range"))
            .is_none()
    );
}

#[test]
fn a_probe_failure_keeps_the_evaluation_failure_behind_it() {
    let error = compile_error(contract::<bool>(
        order_call(),
        "10 / size(request.labels) > 1",
    ))
    .unwrap();

    let CompileError::ProbeFailed { source, .. } = &error else {
        panic!("dividing by the default request's empty list must fail the probe");
    };
    assert!(std::error::Error::source(source).is_some());
    assert!(matches!(
        &**source,
        EvaluationError::Failed {
            source: EvaluationFailure::Execution(_),
            ..
        }
    ));
}

#[test]
fn iterations_within_the_cost_budget_evaluate() {
    let source = "[1, 2, 3].all(x, x > 0)";
    let estimate = CostEstimate::of(&parse(source));
    let compiler = compiler_with(
        4096,
        estimate.single_pass + 3 * estimate.per_iteration,
        OUT_OF_REACH,
    );

    assert_eq!(
        compiler
            .compile_config_expression::<bool>(CelEnvironment::AuthzServe, source)
            .unwrap()
            .evaluate(&Identities::new().serve()),
        Ok(true)
    );
}

#[test]
fn iteration_past_the_cost_budget_fails_and_is_not_absorbed() {
    let source = "[1, 2, 3].all(x, x > 0) || true";
    let estimate = CostEstimate::of(&parse(source));
    let limit = estimate.single_pass + 2 * estimate.per_iteration;
    let compiler = compiler_with(4096, limit, OUT_OF_REACH);

    assert_eq!(
        compiler
            .compile_config_expression::<bool>(CelEnvironment::AuthzServe, source)
            .unwrap()
            .evaluate(&Identities::new().serve()),
        Err(EvaluationError::CostLimitExceeded { limit })
    );
}

#[test]
fn iteration_after_the_deadline_times_out() {
    let compiler = CelCompiler::new(CelLimits::already_spent(4096, u64::MAX));

    assert_eq!(
        compiler
            .compile_config_expression::<bool>(
                CelEnvironment::AuthzServe,
                "[1, 2, 3].all(x, x > 0)"
            )
            .unwrap()
            .evaluate(&Identities::new().serve()),
        Err(EvaluationError::Timeout {
            limit: Duration::ZERO
        }),
        "the deadline is the start of an evaluation whose time is spent, so its first iteration is past it"
    );
}

#[test]
fn iteration_before_the_deadline_evaluates() {
    let compiler = compiler_with(4096, u64::MAX, OUT_OF_REACH);

    assert_eq!(
        compiler
            .compile_config_expression::<bool>(
                CelEnvironment::AuthzServe,
                "[1, 2, 3].all(x, x > 0)"
            )
            .unwrap()
            .evaluate(&Identities::new().serve()),
        Ok(true)
    );
}

#[test]
fn an_expression_without_an_iteration_is_not_timed_out_by_a_spent_deadline() {
    let compiler = CelCompiler::new(CelLimits::already_spent(4096, u64::MAX));

    assert_eq!(
        compiler
            .compile_config_expression::<bool>(CelEnvironment::AuthzServe, "1 + 1 == 2")
            .unwrap()
            .evaluate(&Identities::new().serve()),
        Ok(true),
        "only an iteration polls the deadline"
    );
}

// Results

#[derive(Debug, PartialEq, Eq)]
struct Token;

impl Opaque for Token {
    fn runtime_type_name(&self) -> &'static str {
        "ostrel.test.Token"
    }
}

fn unexpected<T>(expected: ResultType, found: &str) -> Result<T, EvaluationError> {
    Err(EvaluationError::UnexpectedResultType {
        expected,
        found: found.to_owned(),
    })
}

fn strings(values: &[&str]) -> Value {
    Value::List(Arc::new(
        values.iter().map(|value| Value::from(*value)).collect(),
    ))
}

#[test]
fn bool_result_accepts_only_bools() {
    assert_eq!(
        <bool as sealed::FromCel>::from_cel(Value::Bool(true)),
        Ok(true)
    );
    assert_eq!(
        <bool as sealed::FromCel>::from_cel(Value::from("true")),
        unexpected(ResultType::Bool, "string")
    );
}

#[test]
fn string_result_accepts_only_strings() {
    assert_eq!(
        <String as sealed::FromCel>::from_cel(Value::from("acme")),
        Ok("acme".to_owned())
    );
    assert_eq!(
        <String as sealed::FromCel>::from_cel(Value::Int(1)),
        unexpected(ResultType::String, "int")
    );
}

#[test]
fn attribute_result_accepts_strings_bools_ints_and_string_lists() {
    let accepted = [
        (
            Value::from("acme"),
            AttributeValue::String("acme".to_owned()),
        ),
        (Value::Bool(false), AttributeValue::Bool(false)),
        (Value::Int(-1), AttributeValue::Int(-1)),
        (
            strings(&["a", "b"]),
            AttributeValue::StringList(vec!["a".to_owned(), "b".to_owned()]),
        ),
        (strings(&[]), AttributeValue::StringList(Vec::new())),
    ];
    for (value, attribute) in accepted {
        assert_eq!(
            <AttributeValue as sealed::FromCel>::from_cel(value),
            Ok(attribute)
        );
    }
}

#[test]
fn attribute_result_rejects_lists_with_non_string_elements() {
    let mixed = Value::List(Arc::new(vec![Value::from("a"), Value::Int(1)]));

    assert_eq!(
        <AttributeValue as sealed::FromCel>::from_cel(mixed),
        unexpected(ResultType::Attribute, "list")
    );
}

#[test]
fn attribute_result_rejects_every_other_value() {
    let rejected = [
        (Value::from(HashMap::<String, Value>::new()), "map"),
        (Value::Function(Arc::new("f".to_owned()), None), "function"),
        (Value::UInt(1), "uint"),
        (Value::Float(1.0), "double"),
        (Value::Bytes(Arc::new(Vec::new())), "bytes"),
        (Value::Duration(TimeDelta::zero()), "duration"),
        (timestamp(SystemTime::UNIX_EPOCH), "timestamp"),
        (Value::Opaque(Arc::new(Token)), "opaque"),
        (
            Value::Struct(Arc::new(CelStruct::new("ostrel.test.v1.Item".to_owned()))),
            "struct",
        ),
        (Value::Null, "null"),
    ];
    for (value, name) in rejected {
        assert_eq!(
            <AttributeValue as sealed::FromCel>::from_cel(value),
            unexpected(ResultType::Attribute, name),
            "{name}"
        );
    }
}

#[test]
fn dyn_result_of_the_wrong_type_fails_at_runtime() {
    let identities = Identities::new();

    assert_eq!(
        config::<bool>(CelEnvironment::AuthzServe, "dyn(group)")
            .unwrap()
            .evaluate(&identities.serve()),
        unexpected(ResultType::Bool, "string")
    );
}

// Sharing and diagnostics

#[test]
fn clone_evaluates_like_the_original() {
    let original = config::<bool>(CelEnvironment::AuthzServe, "group == 'orders'").unwrap();
    let identities = Identities::new();

    let clone = original.clone();

    assert_eq!(clone.source(), original.source());
    assert_eq!(clone.environment(), original.environment());
    assert_eq!(
        clone.evaluate(&identities.serve()),
        original.evaluate(&identities.serve())
    );
}

#[test]
fn debug_shows_the_environment_source_and_iteration_allowance() {
    let compiled = config::<bool>(CelEnvironment::AuthzServe, "true").unwrap();

    assert_eq!(
        format!("{compiled:?}"),
        format!(
            "CompiledExpression {{ environment: AuthzServe, source: \"true\", iteration_allowance: {}, .. }}",
            u64::MAX
        )
    );
}

#[test]
fn compiler_debug_shows_its_limits() {
    let limits = CelLimits::new(4096, 100_000, OUT_OF_REACH).unwrap();

    assert_eq!(
        format!("{:?}", CelCompiler::new(limits)),
        format!("CelCompiler {{ limits: {limits:?}, .. }}")
    );
}

fn key_for_nobody_of_tenant(source: &str, tenant: &str) -> AnonymousCallerKey {
    compiler().anonymous_caller_key(source, tenant)
}

#[test]
fn a_key_reads_the_tenant_the_cluster_gives_a_caller_nobody_identified() {
    assert_eq!(
        key_for_nobody_of_tenant("tenant", ""),
        AnonymousCallerKey::LeftOut
    );
    assert_eq!(
        key_for_nobody_of_tenant("tenant", "public"),
        AnonymousCallerKey::Applied
    );
    assert_eq!(
        key_for_nobody_of_tenant("tenant + '/' + client.id", "public"),
        AnonymousCallerKey::Applied
    );
    assert_eq!(
        key_for_nobody_of_tenant("tenant == 'public' ? user.subject : 'x'", "public"),
        AnonymousCallerKey::Rejected
    );
    assert_eq!(
        key_for_nobody_of_tenant("tenant == 'public' ? user.subject : 'x'", ""),
        AnonymousCallerKey::Applied
    );
}

fn key_for_nobody(source: &str) -> AnonymousCallerKey {
    compiler().anonymous_caller_key(source, "")
}

#[test]
fn a_key_that_computes_to_nothing_for_a_caller_nobody_identified_leaves_the_quota_out() {
    for source in [
        "client.id",
        "tenant",
        "client.id + tenant",
        "has(user.subject) ? user.subject : client.id",
        "has(client.labels.team) ? client.labels.team : ''",
        "[1, 2].exists(n, tenant == 'a') ? 'x' : tenant",
    ] {
        assert_eq!(
            key_for_nobody(source),
            AnonymousCallerKey::LeftOut,
            "`{source}`"
        );
    }
}

#[test]
fn a_key_that_cannot_be_computed_for_a_caller_nobody_identified_rejects_the_call() {
    for source in [
        "user.subject",
        "client.labels.team",
        "client.id + '/' + user.subject",
        "tenant + user.subject",
    ] {
        assert_eq!(
            key_for_nobody(source),
            AnonymousCallerKey::Rejected,
            "`{source}`"
        );
    }
}

#[test]
fn a_key_that_computes_to_something_for_a_caller_nobody_identified_applies_the_quota() {
    for source in [
        "has(user.subject) ? user.subject : 'anonymous'",
        "client.id == '' ? 'anonymous' : client.id",
        "client.id + '/' + tenant",
    ] {
        assert_eq!(
            key_for_nobody(source),
            AnonymousCallerKey::Applied,
            "`{source}`"
        );
    }
}

#[test]
fn a_key_that_reads_the_request_the_op_or_the_time_as_well_cannot_be_told_statically() {
    for source in [
        "client.id + request.order_id",
        "tenant == '' ? request.order_id : tenant",
        "user.subject + op.id",
        "client.id + string(now)",
    ] {
        assert_eq!(
            key_for_nobody(source),
            AnonymousCallerKey::Undetermined,
            "`{source}`"
        );
    }
}

#[test]
fn a_key_that_names_the_caller_and_does_not_compile_cannot_be_told_statically() {
    assert_eq!(
        key_for_nobody("client.id + unknown_variable"),
        AnonymousCallerKey::Undetermined
    );
}

#[test]
fn a_key_that_names_none_of_the_caller_variables_reads_nobody() {
    for source in [
        "'all'",
        "'client'",
        "request.order_id",
        "op.id",
        "string(now)",
        "[1, 2].exists(client, client == 1)",
    ] {
        assert_eq!(
            key_for_nobody(source),
            AnonymousCallerKey::ReadsNoCaller,
            "`{source}`"
        );
    }
}

#[test]
fn a_key_that_does_not_parse_reads_nobody() {
    assert_eq!(
        key_for_nobody("client.id +"),
        AnonymousCallerKey::ReadsNoCaller
    );
    assert_eq!(key_for_nobody(""), AnonymousCallerKey::ReadsNoCaller);
}

#[test]
fn an_expression_reads_the_request_where_it_names_the_variable_and_not_otherwise() {
    let cases = [
        ("request.sku == 'a'", true),
        ("client.id == 'a' && request.quantity < 3", true),
        ("size(request.sku) > 0", true),
        ("client.id == 'a'", false),
        ("tenant + '-' + op", false),
        ("true", false),
        ("'request'", false),
        ("client.labels['request'] == 'a'", false),
        ("this is not an expression (", true),
    ];

    for (source, reads) in cases {
        assert_eq!(compiler().reads_request(source), reads, "{source}");
    }
}

#[test]
fn no_warning_for_a_key_tells_an_operator_that_callers_nobody_identified_share_a_counter() {
    for kind in [
        AnonymousCallerKey::LeftOut,
        AnonymousCallerKey::Rejected,
        AnonymousCallerKey::Undetermined,
    ] {
        let warning = kind.warning().expect("a warning");
        assert!(!warning.contains("shared by them"), "{warning}");
        assert!(!warning.contains("nobody identified"), "{warning}");
    }
    let left_out = AnonymousCallerKey::LeftOut.warning().expect("a warning");
    assert!(
        left_out.contains("the quota is left out of that caller's calls"),
        "{left_out}"
    );
}

#[test]
fn a_contract_expression_compiled_twice_is_compiled_once_and_both_evaluate_alike() {
    let compiler = compiler();
    let source = "client.id + ':' + op.id";

    let first = compiler
        .compile_contract_expression::<String>(CelEnvironment::Scope, source)
        .unwrap();
    let second = compiler
        .compile_contract_expression::<String>(CelEnvironment::Scope, source)
        .unwrap();

    assert_eq!(compiler.compilations(), 1);
    assert_eq!(first.source(), second.source());
}

#[test]
fn another_text_or_another_environment_is_compiled_again() {
    let compiler = compiler();

    compiler
        .compile_contract_expression::<String>(CelEnvironment::Scope, "client.id")
        .unwrap();
    compiler
        .compile_contract_expression::<String>(CelEnvironment::Scope, "tenant")
        .unwrap();
    compiler
        .compile_contract_expression::<bool>(CelEnvironment::AuthzServe, "true")
        .unwrap();

    assert_eq!(compiler.compilations(), 3);
}

#[test]
fn a_text_kept_for_its_result_type_is_refused_for_another_and_stays_kept() {
    let compiler = compiler();
    compiler
        .compile_contract_expression::<String>(CelEnvironment::Scope, "client.id")
        .unwrap();

    let refused = compiler
        .compile_contract_expression::<AttributeValue>(CelEnvironment::Scope, "client.id")
        .err();
    let compilations_after_the_refusal = compiler.compilations();
    compiler
        .compile_contract_expression::<String>(CelEnvironment::Scope, "client.id")
        .unwrap();

    assert_eq!(
        refused,
        Some(CompileError::EnvironmentResultType {
            environment: ResultType::String,
            requested: ResultType::Attribute,
        })
    );
    assert_eq!(compiler.compilations(), compilations_after_the_refusal);
}

#[test]
fn an_expression_that_does_not_compile_is_refused_each_time_and_never_remembered() {
    let compiler = compiler();

    for _ in 0..2 {
        assert!(
            compiler
                .compile_contract_expression::<String>(CelEnvironment::Scope, "client.(")
                .is_err()
        );
    }

    assert_eq!(compiler.compilations(), 2);
}

#[test]
fn the_memory_of_compiled_expressions_is_bounded_and_a_full_one_still_compiles() {
    let compiler = compiler();
    let distinct = CelCompiler::MEMOIZED_EXPRESSIONS + 5;

    for number in 0..distinct {
        compiler
            .compile_contract_expression::<String>(CelEnvironment::Scope, &format!("'{number}'"))
            .unwrap();
    }
    compiler
        .compile_contract_expression::<String>(CelEnvironment::Scope, "'0'")
        .unwrap();
    compiler
        .compile_contract_expression::<String>(
            CelEnvironment::Scope,
            &format!("'{}'", distinct - 1),
        )
        .unwrap();

    let remembered = u64::try_from(CelCompiler::MEMOIZED_EXPRESSIONS).unwrap();
    assert_eq!(
        compiler.compilations(),
        u64::try_from(distinct).unwrap() + 1,
        "the first of them is remembered and the last, past the bound, is compiled again ({remembered} are kept)"
    );
}

#[test]
fn a_config_expression_compiled_twice_is_compiled_once() {
    let compiler = compiler();

    for _ in 0..2 {
        compiler
            .compile_config_expression::<String>(CelEnvironment::Scope, "tenant")
            .unwrap();
    }

    assert_eq!(compiler.compilations(), 1);
}

#[test]
fn a_config_expression_that_a_contract_would_refuse_is_still_refused_as_a_contract_expression() {
    let compiler = compiler();
    let source = "client.id + ':' + op";
    compiler
        .compile_config_expression::<String>(CelEnvironment::Scope, source)
        .unwrap();

    let refused = compiler
        .compile_contract_expression::<String>(CelEnvironment::Scope, source)
        .err();

    assert!(
        matches!(refused, Some(CompileError::ProbeFailed { .. })),
        "{refused:?}"
    );
}
