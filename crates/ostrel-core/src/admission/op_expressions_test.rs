use std::collections::BTreeMap;
use std::time::SystemTime;

use ostrel_auth::authz::{AuthzDecision, CallRule, CallRuleCache, Denial, GroupTargetCache};
use ostrel_auth::cel::{
    Attributes, CelEnvironment, ClientIdentity, CompileError, CompiledExpression, EvaluationError,
    RequestSchema, Variables,
};
use ostrel_config::CelExpression;
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_registry::op_policy::{
    EffectiveOpPolicy, IdempotencyKeySource, PolicyField, SourceLayer, Sourced, builtin_policy,
};
use prost_reflect::{DynamicMessage, MessageDescriptor, Value};

use super::*;
use crate::admission::caller::Caller;
use crate::test_support::{authz_defaults, cel_compiler, config, op, orders_revision};

fn create_order_type() -> MessageDescriptor {
    static POOL: std::sync::OnceLock<prost_reflect::DescriptorPool> = std::sync::OnceLock::new();
    let pool = POOL.get_or_init(|| {
        let revision = orders_revision(crate::test_support::ORDERS_CONTRACT, 1);
        prost_reflect::DescriptorPool::decode(revision.descriptor_set.as_ref()).unwrap()
    });
    pool.get_message_by_name("acme.orders.v1.CreateOrder")
        .unwrap()
}

fn create_order(quantity: u32) -> DynamicMessage {
    let mut message = DynamicMessage::new(create_order_type());
    message.set_field_by_name("sku", Value::String("A-1".to_owned()));
    message.set_field_by_name("quantity", Value::U32(quantity));
    message
}

fn caller(client_id: &str, tenant: &str) -> Caller {
    let labels = if tenant.is_empty() {
        BTreeMap::new()
    } else {
        BTreeMap::from([("tenant".to_owned(), tenant.to_owned())])
    };
    Caller {
        client: ClientIdentity {
            id: client_id.to_owned(),
            labels,
        },
        user: Attributes::default(),
        tenant: tenant.to_owned(),
        anonymous: false,
    }
}

fn now() -> SystemTime {
    SystemTime::UNIX_EPOCH
}

fn create() -> OpId {
    op("acme.orders.v1.Orders/Create")
}

fn context<'a>(op: &'a OpId, caller: &'a Caller, request: &'a DynamicMessage) -> CallContext<'a> {
    CallContext {
        op,
        caller,
        request,
        now: now(),
    }
}

/// The test cluster's policy for an op without options: `authz.call` is the cluster default.
fn cluster_policy() -> EffectiveOpPolicy {
    let mut policy = builtin_policy();
    policy.authz.call = Sourced::new(config().auth.authz.default_call, SourceLayer::Cluster);
    policy
}

fn with_op_call_rule(source: &str) -> EffectiveOpPolicy {
    let mut policy = cluster_policy();
    policy.authz.call = Sourced::new(CelExpression::new(source), SourceLayer::Op);
    policy
}

fn with_target(source: &str, layer: SourceLayer) -> EffectiveOpPolicy {
    let mut policy = cluster_policy();
    policy.group_selection.target = Sourced::new(Some(CelExpression::new(source)), layer);
    policy
}

fn authorize(
    policy: &EffectiveOpPolicy,
    caller: &Caller,
    request: &DynamicMessage,
) -> Result<(), Rejection> {
    let op = create();
    authorize_call(
        policy,
        &context(&op, caller, request),
        &cel_compiler(),
        &authz_defaults(),
        &CallRuleCache::with_capacity(0),
    )
}

#[test]
fn the_cluster_default_call_rule_allows_and_denies_by_its_own_text() {
    let request = create_order(2);

    assert_eq!(
        (
            authorize(&cluster_policy(), &caller("orders-app", "acme"), &request),
            authorize(&cluster_policy(), &caller("billing-app", ""), &request),
        ),
        (
            Ok(()),
            Err(Rejection::PermissionDenied(Denial::RuleNotSatisfied))
        )
    );
}

#[test]
fn a_contract_call_rule_is_evaluated_against_the_request() {
    let policy = with_op_call_rule("request.quantity < 10");

    assert_eq!(
        (
            authorize(&policy, &caller("billing-app", ""), &create_order(2)),
            authorize(&policy, &caller("billing-app", ""), &create_order(20)),
        ),
        (
            Ok(()),
            Err(Rejection::PermissionDenied(Denial::RuleNotSatisfied))
        )
    );
}

#[test]
fn a_call_rule_that_fails_to_evaluate_denies() {
    let source = "client.labels['team'] == 'orders'";
    let policy = with_op_call_rule(source);
    let caller = caller("orders-app", "acme");
    let request = create_order(2);
    let decision = CallRule::compile_contract(
        &cel_compiler(),
        &CelExpression::new(source),
        create_order_type(),
    )
    .unwrap()
    .authorize(
        &caller.client,
        &caller.user,
        &caller.tenant,
        &request,
        &create(),
        now(),
    );
    assert!(matches!(decision, AuthzDecision::Deny(_)));
    assert_eq!(
        authorize(&policy, &caller, &request),
        Err(Rejection::PermissionDenied(Denial::EvaluationFailed(
            EvaluationError::MissingValue {
                message: "No such key: team".to_owned()
            }
        )))
    );
}

#[test]
fn a_contract_call_rule_that_no_longer_compiles_makes_the_policy_invalid() {
    let source = "request.colour == 'red'";
    let error = CallRule::compile_contract(
        &cel_compiler(),
        &CelExpression::new(source),
        create_order_type(),
    )
    .unwrap_err();

    assert_eq!(
        authorize(
            &with_op_call_rule(source),
            &caller("orders-app", "acme"),
            &create_order(2)
        ),
        Err(Rejection::ExpressionUncompilable {
            field: PolicyField::AuthzCall,
            error,
        })
    );
}

fn target(policy: &EffectiveOpPolicy, caller: &Caller) -> Result<Option<String>, Rejection> {
    let op = create();
    let request = create_order(2);
    resolve_target(
        policy,
        &context(&op, caller, &request),
        &cel_compiler(),
        &GroupTargetCache::with_capacity(0),
    )
}

#[test]
fn an_op_without_a_target_expression_computes_no_target() {
    assert_eq!(
        target(&cluster_policy(), &caller("orders-app", "acme")),
        Ok(None)
    );
}

#[test]
fn a_contract_target_expression_computes_the_target_from_identity_and_request() {
    let by_tenant = with_target("'tenant-' + tenant", SourceLayer::Op);
    let by_request = with_target("'q-' + string(request.quantity)", SourceLayer::Service);

    assert_eq!(
        (
            target(&by_tenant, &caller("orders-app", "acme")),
            target(&by_request, &caller("orders-app", "acme")),
        ),
        (
            Ok(Some("tenant-acme".to_owned())),
            Ok(Some("q-2".to_owned()))
        )
    );
}

#[test]
fn a_cluster_target_expression_has_no_request_type() {
    assert_eq!(
        target(
            &with_target("'q-' + string(request.quantity)", SourceLayer::Cluster),
            &caller("orders-app", "acme")
        ),
        Err(Rejection::ExpressionUncompilable {
            field: PolicyField::GroupSelectionTarget,
            error: CompileError::RequestSchemaUnavailable,
        })
    );
}

#[test]
fn a_target_expression_that_fails_to_evaluate_rejects_the_call() {
    let source = "client.labels['zone']";
    let caller = caller("billing-app", "");
    let request = create_order(2);
    let op = create();
    let compiled: CompiledExpression<String> = cel_compiler()
        .compile_contract_expression(
            CelEnvironment::GroupTarget(RequestSchema::Message(create_order_type())),
            source,
        )
        .unwrap();
    let error = compiled
        .evaluate(&Variables::Call {
            client: &caller.client,
            user: &caller.user,
            tenant: &caller.tenant,
            request: &request,
            op: &op,
            now: now(),
        })
        .unwrap_err();

    assert_eq!(
        target(&with_target(source, SourceLayer::Op), &caller),
        Err(Rejection::TargetUnresolved(error))
    );
}

fn scope(policy: &EffectiveOpPolicy, caller: &Caller) -> Result<String, Rejection> {
    resolve_scope(policy, caller, &create(), &cel_compiler())
}

#[test]
fn the_scope_expression_of_an_op_is_compiled_once_however_many_calls_resolve_it() {
    let compiler = cel_compiler();
    let mut policy = cluster_policy();
    policy.idempotency.scope = Sourced::new(CelExpression::new("tenant"), SourceLayer::Op);
    policy.idempotency.key_source =
        Sourced::new(Some(IdempotencyKeySource::Header), SourceLayer::Op);
    let caller = caller("orders-app", "acme");

    for _ in 0..3 {
        resolve_scope(&policy, &caller, &create(), &compiler).unwrap();
    }

    assert_eq!(compiler.compilations(), 1);
}

#[test]
fn a_non_idempotent_op_scopes_calls_by_tenant_else_client_with_the_default_expression() {
    let mut policy = cluster_policy();
    policy.idempotency.scope = Sourced::new(CelExpression::new("'ignored'"), SourceLayer::Op);

    assert_eq!(
        [
            scope(&policy, &caller("orders-app", "acme")),
            scope(&policy, &caller("billing-app", "")),
            scope(&policy, &caller("", "")),
        ],
        [
            Ok("tenant:acme".to_owned()),
            Ok("client:billing-app".to_owned()),
            Ok(String::new()),
        ]
    );
}

#[test]
fn an_idempotent_op_scopes_calls_with_its_scope_expression() {
    let mut policy = cluster_policy();
    policy.idempotency.key_source =
        Sourced::new(Some(IdempotencyKeySource::Header), SourceLayer::Op);
    policy.idempotency.scope =
        Sourced::new(CelExpression::new("'team:' + client.id"), SourceLayer::Op);

    assert_eq!(
        scope(&policy, &caller("orders-app", "acme")),
        Ok("team:orders-app".to_owned())
    );
}

#[test]
fn a_scope_expression_that_fails_to_evaluate_rejects_the_call() {
    let source = "client.labels['team']";
    let mut policy = cluster_policy();
    policy.idempotency.key_source =
        Sourced::new(Some(IdempotencyKeySource::Header), SourceLayer::Op);
    policy.idempotency.scope = Sourced::new(CelExpression::new(source), SourceLayer::Op);
    let caller = caller("billing-app", "");
    let compiled: CompiledExpression<String> = cel_compiler()
        .compile_config_expression(CelEnvironment::Scope, source)
        .unwrap();
    let error = compiled
        .evaluate(&Variables::Scope {
            client: &caller.client,
            user: &caller.user,
            tenant: &caller.tenant,
            op: &create(),
        })
        .unwrap_err();

    assert_eq!(
        scope(&policy, &caller),
        Err(Rejection::ScopeUnresolved(error))
    );
}

#[test]
fn a_scope_expression_that_no_longer_compiles_makes_the_policy_invalid() {
    let mut policy = cluster_policy();
    policy.idempotency.key_source =
        Sourced::new(Some(IdempotencyKeySource::Header), SourceLayer::Op);
    policy.idempotency.scope = Sourced::new(CelExpression::new("request.sku"), SourceLayer::Op);

    assert_eq!(
        scope(&policy, &caller("orders-app", "acme")),
        Err(Rejection::ExpressionUncompilable {
            field: PolicyField::IdempotencyScope,
            error: CompileError::RequestInIdentityOnlyScope,
        })
    );
}
