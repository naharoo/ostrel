use ostrel_auth::cel::{CompileError, ResultType};

use super::*;
use crate::contract_descriptor::ElementPath;
use crate::contract_descriptor::test_support::{orders_pool, package};
use crate::contract_ops::read_contract_ops;
use crate::pipeline::test_support::{cel_compiler, rules};

/// The errors of compiling the contract expressions of the `acme.orders.v1` contract `body`.
fn compile(body: &str) -> Vec<CelError> {
    let rules = rules();
    let ops = read_contract_ops(&orders_pool(body), &package(), rules.policy());
    assert_eq!(ops.errors, [], "test options read");
    match compile_contract_expressions(&ops.ops, &cel_compiler()) {
        Ok(()) => Vec::new(),
        Err(errors) => errors.as_slice().to_vec(),
    }
}

fn error(path: &str, source: CompileError) -> CelError {
    CelError {
        path: ElementPath::literal(path),
        source,
    }
}

#[test]
fn expressions_that_compile_in_their_environments_pass() {
    assert_eq!(
        compile(
            r#"
message Req { string tenant_id = 1; string region = 2; }
message Res {}
service Orders {
  rpc Create(Req) returns (Res) {
    option (ostrel.op) = {
      authz: { call: "request.tenant_id == tenant" serve: "group != ''" cancel: "caller.client.id == call.client_id" }
      group_selection: { mode: TARGETED target: "request.region" }
      quotas: [{ name: "per-tenant" kind: RATE key: "request.tenant_id" rate_per_second: 1 burst: 1 }]
      idempotency: { key_header: true scope: "tenant" }
    };
  }
}
"#
        ),
        []
    );
}

#[test]
fn a_request_field_the_request_message_lacks_is_an_error() {
    assert_eq!(
        compile(
            r#"
message Req { string id = 1; }
message Res {}
service Orders {
  rpc Create(Req) returns (Res) { option (ostrel.op) = { authz: { call: "request.nope == ''" } }; }
}
"#
        ),
        [error(
            "acme.orders.v1.Orders/Create#ostrel.op.authz.call",
            CompileError::UnknownField {
                path: "request".to_owned(),
                field: "nope".to_owned(),
            }
        )]
    );
}

#[test]
fn an_expression_of_the_wrong_result_type_is_an_error() {
    assert_eq!(
        compile(
            r#"
message Req {}
message Res {}
service Orders {
  rpc Create(Req) returns (Res) { option (ostrel.op) = { group_selection: { mode: TARGETED target: "1 == 1" } }; }
}
"#
        ),
        [error(
            "acme.orders.v1.Orders/Create#ostrel.op.group_selection.target",
            CompileError::ResultTypeMismatch {
                expected: ResultType::String,
                found: "bool".to_owned(),
            }
        )]
    );
}

#[test]
fn a_service_default_expression_is_reported_once_at_the_service() {
    assert_eq!(
        compile(
            r#"
message Req {}
message Res {}
service Orders {
  option (ostrel.service_defaults) = { authz: { serve: "nobody" } };
  rpc Create(Req) returns (Res);
  rpc Cancel(Req) returns (Res);
}
"#
        ),
        [error(
            "acme.orders.v1.Orders#ostrel.service_defaults.authz.serve",
            CompileError::UnknownVariable {
                name: "nobody".to_owned(),
            }
        )]
    );
}

#[test]
fn every_expression_of_every_op_is_compiled_in_a_fixed_order() {
    assert_eq!(
        compile(
            r#"
message Req {}
message Res {}
service Orders {
  rpc Create(Req) returns (Res) {
    option (ostrel.op) = {
      authz: { call: "a" serve: "b" cancel: "c" }
      group_selection: { mode: TARGETED target: "d" }
      quotas: [{ name: "q1" kind: CONCURRENCY key: "e" max_in_flight: 1 }, { name: "q2" kind: CONCURRENCY key: "f" max_in_flight: 1 }]
      idempotency: { key_header: true scope: "g" }
    };
  }
  rpc Cancel(Req) returns (Res) { option (ostrel.op) = { authz: { call: "h" } }; }
}
"#
        ),
        [
            ("acme.orders.v1.Orders/Create#ostrel.op.authz.call", "a"),
            ("acme.orders.v1.Orders/Create#ostrel.op.authz.serve", "b"),
            ("acme.orders.v1.Orders/Create#ostrel.op.authz.cancel", "c"),
            (
                "acme.orders.v1.Orders/Create#ostrel.op.group_selection.target",
                "d"
            ),
            ("acme.orders.v1.Orders/Create#ostrel.op.quotas[q1].key", "e"),
            ("acme.orders.v1.Orders/Create#ostrel.op.quotas[q2].key", "f"),
            (
                "acme.orders.v1.Orders/Create#ostrel.op.idempotency.scope",
                "g"
            ),
            ("acme.orders.v1.Orders/Cancel#ostrel.op.authz.call", "h"),
        ]
        .map(|(path, name)| error(
            path,
            CompileError::UnknownVariable {
                name: name.to_owned(),
            }
        ))
    );
}

#[test]
fn expressions_from_the_cluster_are_not_compiled_again() {
    assert_eq!(
        compile(
            "message Req {}\nmessage Res {}\nservice Orders { rpc Create(Req) returns (Res); }"
        ),
        []
    );
}

#[test]
fn cel_error_messages_name_the_expression_and_the_problem() {
    assert_eq!(
        error(
            "a.v1.S/M#ostrel.op.authz.call",
            CompileError::UnknownVariable {
                name: "x".to_owned(),
            }
        )
        .to_string(),
        "a.v1.S/M#ostrel.op.authz.call: unknown variable `x`"
    );
}
