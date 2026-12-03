use ostrel_config::CelExpression;

use super::*;
use crate::op_policy::{SourceLayer, Sourced, builtin_policy};
use crate::semantic_rules::SemanticRule;
use crate::semantic_rules::test_contracts::{cel_compiler, described, fixture_method, from_op};

fn scope_violations(scope: Sourced<CelExpression>) -> Vec<SemanticViolation> {
    let method = fixture_method("Create");
    let mut policy = builtin_policy();
    policy.idempotency.scope = scope;
    violations(&ResolvedOp::new(&method, &policy), &cel_compiler())
}

#[test]
fn default_scope_breaks_no_scope_rule() {
    let method = fixture_method("Create");
    let policy = builtin_policy();

    assert_eq!(
        violations(&ResolvedOp::new(&method, &policy), &cel_compiler()),
        []
    );
}

#[test]
fn scope_of_identity_variables_passes() {
    for scope in ["tenant", "client.id", "user.issuer + user.subject"] {
        assert_eq!(
            scope_violations(from_op(CelExpression::new(scope))),
            [],
            "scope {scope}"
        );
    }
}

#[test]
fn scope_referencing_request_breaks_scope_identity_only() {
    assert_eq!(
        described(&scope_violations(from_op(CelExpression::new(
            "request.order_id"
        )))),
        [(
            SemanticRule::ScopeIdentityOnly,
            "acme.orders.v1.Orders/Create#ostrel.op.idempotency.scope",
            "`idempotency.scope` references `request`; a scope may reference only `client`, `user`, `tenant` and `op`"
        )]
    );
}

#[test]
fn scope_referencing_request_from_service_defaults_points_at_the_service() {
    assert_eq!(
        described(&scope_violations(Sourced::new(
            CelExpression::new("tenant + request.order_id"),
            SourceLayer::Service
        ))),
        [(
            SemanticRule::ScopeIdentityOnly,
            "acme.orders.v1.Orders#ostrel.service_defaults.idempotency.scope",
            "`idempotency.scope` references `request`; a scope may reference only `client`, `user`, `tenant` and `op`"
        )]
    );
}

#[test]
fn scope_with_a_local_named_request_passes() {
    assert_eq!(
        scope_violations(from_op(CelExpression::new(
            "[tenant].map(request, request)[0]"
        ))),
        []
    );
}

#[test]
fn scope_that_fails_to_compile_for_another_reason_is_left_to_the_cel_check() {
    for scope in ["tenant +", "unknown_variable", "tenant == 'a'"] {
        assert_eq!(
            scope_violations(from_op(CelExpression::new(scope))),
            [],
            "scope {scope}"
        );
    }
}
