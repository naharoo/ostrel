use super::*;
use crate::contract_descriptor::test_support::orders_pool;
use crate::op_policy::{SourceLayer, Sourced, builtin_policy};
use crate::semantic_rules::SemanticRule;
use crate::semantic_rules::test_contracts::{described, fixture_method, from_op, method};

fn errors_violations(errors: Sourced<Vec<String>>) -> Vec<SemanticViolation> {
    let method = fixture_method("Create");
    let mut policy = builtin_policy();
    policy.errors = errors;
    violations(&ResolvedOp::new(&method, &policy))
}

fn declared(names: &[&str]) -> Sourced<Vec<String>> {
    from_op(names.iter().map(|&name| name.to_owned()).collect())
}

#[test]
fn op_without_declared_errors_passes() {
    assert_eq!(errors_violations(declared(&[])), []);
}

#[test]
fn errors_resolving_relative_to_the_package_or_fully_qualified_pass() {
    assert_eq!(
        errors_violations(declared(&[
            "OrderAlreadyExists",
            "acme.orders.v1.InsufficientStock",
            "ostrel.OpOptions",
        ])),
        []
    );
}

#[test]
fn name_is_resolved_relative_to_the_package_before_fully_qualified() {
    let pool = orders_pool(
        "message Reply {}\n\
         message Request {}\n\
         message ostrel { message OpOptions {} }\n\
         service Orders { rpc Create(Request) returns (Reply); }",
    );
    let method = method(&pool, "Create");
    let mut policy = builtin_policy();
    policy.errors = declared(&["ostrel.OpOptions", "acme.orders.v1.ostrel.OpOptions"]);

    assert_eq!(
        described(&violations(&ResolvedOp::new(&method, &policy))),
        [(
            SemanticRule::ErrorsResolve,
            "acme.orders.v1.Orders/Create#ostrel.op.errors",
            "`acme.orders.v1.ostrel.OpOptions` resolves to `acme.orders.v1.ostrel.OpOptions`, which is already declared"
        )]
    );
}

#[test]
fn error_naming_no_type_breaks_errors_resolve() {
    assert_eq!(
        described(&errors_violations(declared(&["Missing"]))),
        [(
            SemanticRule::ErrorsResolve,
            "acme.orders.v1.Orders/Create#ostrel.op.errors",
            "`Missing` does not resolve to a message type"
        )]
    );
}

#[test]
fn error_naming_an_enum_breaks_errors_resolve() {
    assert_eq!(
        described(&errors_violations(declared(&["Kind"]))),
        [(
            SemanticRule::ErrorsResolve,
            "acme.orders.v1.Orders/Create#ostrel.op.errors",
            "`Kind` does not resolve to a message type"
        )]
    );
}

#[test]
fn errors_resolving_to_the_same_type_break_errors_resolve() {
    assert_eq!(
        described(&errors_violations(declared(&[
            "OrderAlreadyExists",
            "acme.orders.v1.OrderAlreadyExists",
            "OrderAlreadyExists",
        ]))),
        [
            (
                SemanticRule::ErrorsResolve,
                "acme.orders.v1.Orders/Create#ostrel.op.errors",
                "`acme.orders.v1.OrderAlreadyExists` resolves to `acme.orders.v1.OrderAlreadyExists`, which is already declared"
            ),
            (
                SemanticRule::ErrorsResolve,
                "acme.orders.v1.Orders/Create#ostrel.op.errors",
                "`OrderAlreadyExists` resolves to `acme.orders.v1.OrderAlreadyExists`, which is already declared"
            ),
        ]
    );
}

#[test]
fn every_unresolved_error_is_reported_at_the_service_defaults() {
    assert_eq!(
        described(&errors_violations(Sourced::new(
            vec!["Missing".to_owned(), "Reply".to_owned(), "Gone".to_owned()],
            SourceLayer::Service
        ))),
        [
            (
                SemanticRule::ErrorsResolve,
                "acme.orders.v1.Orders#ostrel.service_defaults.errors",
                "`Missing` does not resolve to a message type"
            ),
            (
                SemanticRule::ErrorsResolve,
                "acme.orders.v1.Orders#ostrel.service_defaults.errors",
                "`Gone` does not resolve to a message type"
            ),
        ]
    );
}
