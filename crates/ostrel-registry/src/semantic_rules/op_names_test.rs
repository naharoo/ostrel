use ostrel_gateway_proto::identifiers::MAX_OP_NAMES_BYTES;

use super::*;
use crate::contract_descriptor::test_support::orders_pool;
use crate::op_policy::{EffectiveOpPolicy, SourceLayer, Sourced, builtin_policy};
use crate::semantic_rules::SemanticRule;
use crate::semantic_rules::test_contracts::{described, method};

/// `acme.orders.v1.Orders/Create` (28 bytes), `acme.orders.v1.Req` (18) and the response named `Res` and `pad`.
const SHORT_NAMES: usize = 28 + 18 + "acme.orders.v1.Res".len();

fn violations_of(rpc: &str, messages: &str, policy: &EffectiveOpPolicy) -> Vec<SemanticViolation> {
    let pool = orders_pool(&format!(
        "message Req {{ string order_id = 1; }}\n{messages}\nservice Orders {{ {rpc} }}"
    ));
    let method = method(&pool, "Create");
    violations(&ResolvedOp::new(&method, policy))
}

/// A response named so that the three names of `Create` total `total` bytes.
fn totalling(total: usize) -> Vec<SemanticViolation> {
    let padding = "x".repeat(total - SHORT_NAMES);
    violations_of(
        &format!("rpc Create(Req) returns (Res{padding});"),
        &format!("message Res{padding} {{}}"),
        &builtin_policy(),
    )
}

#[test]
fn names_that_total_the_bound_exactly_break_nothing() {
    assert_eq!(totalling(MAX_OP_NAMES_BYTES), []);
}

#[test]
fn names_one_byte_over_the_bound_break_the_rule_naming_the_total_and_the_bound() {
    assert_eq!(
        described(&totalling(MAX_OP_NAMES_BYTES + 1)),
        [(
            SemanticRule::OpNamesTooLong,
            "acme.orders.v1.Orders/Create",
            "the names of the op, its request, its response and its declared errors total 2049 bytes, over the 2048 a frame may carry beside a payload"
        )]
    );
}

#[test]
fn an_op_of_short_names_breaks_nothing() {
    assert_eq!(totalling(SHORT_NAMES), []);
}

/// The names of `Create` with one declared error whose name is `error`, in the message `Err` of the contract.
fn declaring(error: &str, messages: &str) -> Vec<SemanticViolation> {
    let mut policy = builtin_policy();
    policy.errors = Sourced::new(vec![error.to_owned()], SourceLayer::Op);
    violations_of("rpc Create(Req) returns (Res);", messages, &policy)
}

#[test]
fn the_name_of_a_declared_error_counts_and_the_bound_holds_for_the_sum_of_every_name() {
    let padding_for_bound =
        "e".repeat(MAX_OP_NAMES_BYTES - SHORT_NAMES - "acme.orders.v1.Err".len());
    let at = format!("Err{padding_for_bound}");
    let over = format!("Err{padding_for_bound}e");

    assert_eq!(
        declaring(&at, &format!("message Res {{}}\nmessage {at} {{}}")),
        []
    );
    assert_eq!(
        declaring(&over, &format!("message Res {{}}\nmessage {over} {{}}"))
            .iter()
            .map(|violation| violation.rule)
            .collect::<Vec<_>>(),
        [SemanticRule::OpNamesTooLong]
    );
}

#[test]
fn a_declared_error_that_does_not_resolve_counts_as_it_is_written() {
    let written = "N".repeat(MAX_OP_NAMES_BYTES);

    assert_eq!(
        declaring(&written, "message Res {}")
            .iter()
            .map(|violation| violation.rule)
            .collect::<Vec<_>>(),
        [SemanticRule::OpNamesTooLong]
    );
}
