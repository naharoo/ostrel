use ostrel_gateway_proto::canonical_descriptor_set::canonicalize;
use ostrel_gateway_proto::identifiers::OpId;
use prost::Message as _;
use prost_types::FileDescriptorSet;

use super::*;
use crate::request::Request;
const SERVICE_DEFAULTS_DO_NOT_READ: &str = "the `(ostrel.service_defaults)` options of \
     `acme.orders.v1.Orders` do not read: failed to decode Protobuf message: invalid wire type: \
     LengthDelimited (expected Varint)";
const OP_OPTIONS_DO_NOT_READ: &str = "the `(ostrel.op)` options of \
     `acme.orders.v1.Orders/Create` do not read: failed to decode Protobuf message: invalid wire \
     type: LengthDelimited (expected Varint)";

use crate::test_support::{
    ORDERS_FILE, ORDERS_HEADER, PARAMETER, descriptor_set_of, orders_descriptor_set,
    orders_request, request_of, request_with_a_clashing_pair, request_with_a_clashing_pair_nested,
    request_with_a_pair_split_over_two_messages,
};

const ONE_OP: &str = r"
message M {}
service Orders {
  rpc Create(M) returns (M);
}
";

/// A contract whose own `ostrel/options.proto` declares the Ostrel extensions over a message that is
/// no `OpOptions`: its `dispatch` is a string where Ostrel's own is an enum.
const FOREIGN_OPTIONS: &str = r#"
syntax = "proto3";
package ostrel;
import "google/protobuf/descriptor.proto";
message OpOptions { string dispatch = 1; }
extend google.protobuf.MethodOptions { OpOptions op = 50100; }
extend google.protobuf.ServiceOptions { OpOptions service_defaults = 50101; }
"#;

const FOREIGN_OP_OPTIONS: &str = r#"
syntax = "proto3";
package acme.orders.v1;
import "ostrel/options.proto";
message M {}
service Orders {
  rpc Create(M) returns (M) { option (ostrel.op) = { dispatch: "unicast" }; }
}
"#;

const FOREIGN_SERVICE_DEFAULTS: &str = r#"
syntax = "proto3";
package acme.orders.v1;
import "ostrel/options.proto";
message M {}
service Orders {
  option (ostrel.service_defaults) = { dispatch: "unicast" };
  rpc Create(M) returns (M);
}
"#;

const HEALTH_SOURCE: &str = r#"syntax = "proto3"; package acme.common.v1; message M {} service Health { rpc Check(M) returns (M); }"#;

const IMPORTING_ORDERS_SOURCE: &str = r#"syntax = "proto3"; package acme.orders.v1; import "acme/common/v1/health.proto"; message M {} service Orders { rpc Create(M) returns (M); }"#;

fn op(text: &str) -> OpId {
    text.parse().expect("the test OpId is valid")
}

fn contract_of(body: &str) -> Contract {
    Contract::of_request(&orders_request(body)).expect("the test contract reads")
}

fn error_of(body: &str) -> ContractError {
    Contract::of_request(&orders_request(body)).expect_err("the test contract is refused")
}

#[test]
fn a_contract_is_the_package_of_the_files_to_generate() {
    let contract = contract_of(ONE_OP);

    assert_eq!(contract.package().as_str(), "acme.orders.v1");
}

#[test]
fn every_service_of_the_files_to_generate_becomes_a_service() {
    let contract = contract_of(
        r"
message M {}
service Orders {
  rpc Create(M) returns (M);
  rpc Cancel(M) returns (M);
}
service Quotes {
  rpc Quote(M) returns (M);
}
",
    );

    let services: Vec<&str> = contract.services().iter().map(Service::name).collect();
    assert_eq!(services, ["Orders", "Quotes"]);
    let ops: Vec<String> = contract.services()[0]
        .ops()
        .iter()
        .map(|op| op.id().to_string())
        .collect();
    assert_eq!(
        ops,
        [
            "acme.orders.v1.Orders/Create",
            "acme.orders.v1.Orders/Cancel"
        ]
    );
}

#[test]
fn a_service_without_an_rpc_beside_one_with_an_rpc_generates_nothing() {
    let contract = contract_of(
        r"
message M {}
service Empty {}
service Orders {
  rpc Create(M) returns (M);
}
",
    );

    let services: Vec<&str> = contract.services().iter().map(Service::name).collect();
    assert_eq!(services, ["Orders"]);
}

#[test]
fn files_of_two_packages_are_two_contracts() {
    let error = Contract::of_request(&request_of(
        &[
            ("acme/common/v1/health.proto", HEALTH_SOURCE),
            (ORDERS_FILE, IMPORTING_ORDERS_SOURCE),
        ],
        PARAMETER,
    ))
    .expect_err("two packages are two contracts");

    assert_eq!(
        error,
        ContractError::MoreThanOneContract {
            packages: vec!["acme.common.v1".to_owned(), "acme.orders.v1".to_owned()]
        }
    );
}

#[test]
fn a_service_of_an_imported_file_is_not_an_op_of_the_contract() {
    let contract = Contract::of_request(&Request::of(
        vec![ORDERS_FILE.to_owned()],
        PARAMETER.to_owned(),
        &descriptor_set_of(&[
            ("acme/common/v1/health.proto", HEALTH_SOURCE),
            (ORDERS_FILE, IMPORTING_ORDERS_SOURCE),
        ]),
    ))
    .expect("the contract reads");

    let services: Vec<&str> = contract.services().iter().map(Service::name).collect();
    assert_eq!(services, ["Orders"]);
}

#[test]
fn only_the_files_to_generate_decide_the_contract() {
    let contract = Contract::of_request(&request_of(
        &[(
            ORDERS_FILE,
            r#"syntax = "proto3"; package acme.orders.v1; import "ostrel/options.proto"; message M {} service Orders { rpc Create(M) returns (M); }"#,
        )],
        "lang=rust,rust_messages_path=crate::pb",
    ))
    .expect("the contract reads");

    assert_eq!(contract.package().as_str(), "acme.orders.v1");
    assert_eq!(contract.services().len(), 1);
}

#[test]
fn an_op_carries_the_full_names_of_its_request_and_response() {
    let contract = contract_of(
        r"
message CreateOrderRequest {}
message CreateOrderResponse {}
service Orders {
  rpc Create(CreateOrderRequest) returns (CreateOrderResponse);
}
",
    );

    let created = &contract.services()[0].ops()[0];
    assert_eq!(
        created.request_type().full_name(),
        "acme.orders.v1.CreateOrderRequest"
    );
    assert_eq!(created.request_type().nesting(), ["CreateOrderRequest"]);
    assert_eq!(
        created.response_type().full_name(),
        "acme.orders.v1.CreateOrderResponse"
    );
}

#[test]
fn a_nested_message_keeps_the_messages_it_is_nested_in() {
    let contract = contract_of(
        r"
message Quote { message Line { string sku = 1; } }
message M {}
service Quotes {
  rpc Price(Quote.Line) returns (M);
}
",
    );

    assert_eq!(
        contract.services()[0].ops()[0].request_type().nesting(),
        ["Quote", "Line"]
    );
}

#[test]
fn an_op_declares_the_errors_its_options_list() {
    let contract = contract_of(
        r#"
message M {}
message InsufficientStock {}
message OrderAlreadyExists {}
service Orders {
  rpc Create(M) returns (M) {
    option (ostrel.op) = {
      errors: ["acme.orders.v1.InsufficientStock", "acme.orders.v1.OrderAlreadyExists"]
    };
  }
}
"#,
    );

    let declared: Vec<&str> = contract.services()[0].ops()[0]
        .declared_errors()
        .iter()
        .map(MessageType::full_name)
        .collect();
    assert_eq!(
        declared,
        [
            "acme.orders.v1.InsufficientStock",
            "acme.orders.v1.OrderAlreadyExists"
        ]
    );
}

#[test]
fn an_op_declares_no_error_when_its_options_list_none() {
    let contract = contract_of(ONE_OP);

    assert_eq!(contract.services()[0].ops()[0].declared_errors(), []);
}

#[test]
fn a_declared_error_that_is_no_message_of_the_pool_is_refused() {
    assert_eq!(
        error_of(
            r#"
message M {}
service Orders {
  rpc Create(M) returns (M) {
    option (ostrel.op) = { errors: ["acme.orders.v1.Missing"] };
  }
}
"#
        ),
        ContractError::DeclaredErrorUnknown {
            op: op("acme.orders.v1.Orders/Create"),
            type_name: "acme.orders.v1.Missing".to_owned()
        }
    );
}

#[test]
fn a_declared_error_listed_twice_is_refused() {
    assert_eq!(
        error_of(
            r#"
message M {}
message InsufficientStock {}
service Orders {
  rpc Create(M) returns (M) {
    option (ostrel.op) = {
      errors: ["acme.orders.v1.InsufficientStock", "acme.orders.v1.InsufficientStock"]
    };
  }
}
"#
        ),
        ContractError::DuplicateDeclaredError {
            op: op("acme.orders.v1.Orders/Create"),
            type_name: "acme.orders.v1.InsufficientStock".to_owned()
        }
    );
}

#[test]
fn a_type_of_another_package_cannot_be_named_in_the_stub() {
    assert_eq!(
        Contract::of_request(&Request::of(
            vec![ORDERS_FILE.to_owned()],
            PARAMETER.to_owned(),
            &descriptor_set_of(&[
                (
                    "acme/common/v1/problem.proto",
                    r#"syntax = "proto3"; package acme.common.v1; message Problem {}"#,
                ),
                (
                    ORDERS_FILE,
                    r#"syntax = "proto3"; package acme.orders.v1; import "acme/common/v1/problem.proto"; service Orders { rpc Create(acme.common.v1.Problem) returns (acme.common.v1.Problem); }"#,
                ),
            ]),
        ))
        .expect_err("a type outside the contract is refused"),
        ContractError::TypeOutsideContract {
            op: op("acme.orders.v1.Orders/Create"),
            type_name: "acme.common.v1.Problem".to_owned()
        }
    );
}

#[test]
fn a_deprecated_op_is_marked_deprecated() {
    let contract = contract_of(
        r"
message M {}
service Orders {
  rpc Create(M) returns (M);
  rpc Cancel(M) returns (M) { option deprecated = true; }
}
",
    );

    let ops = contract.services()[0].ops();
    assert!(!ops[0].is_deprecated());
    assert!(ops[1].is_deprecated());
}

#[test]
fn every_op_has_the_exchange_pattern_its_rpc_declares() {
    let contract = contract_of(
        r"
        message M {}
        service Orders {
          rpc Create(M) returns (M);
          rpc Watch(M) returns (stream M);
          rpc Upload(stream M) returns (M);
          rpc Chat(stream M) returns (stream M);
        }
        ",
    );

    let patterns: Vec<_> = contract.services()[0]
        .ops()
        .iter()
        .map(|op| (op.exchange_pattern(), op.is_streaming()))
        .collect();
    assert_eq!(
        patterns,
        [
            (ExchangePattern::RequestResponse, false),
            (ExchangePattern::RequestStream, true),
            (ExchangePattern::StreamRequest, true),
            (ExchangePattern::Channel, true),
        ]
    );
}

#[test]
fn a_streaming_op_that_names_a_key_or_a_broadcast_is_refused_with_the_option_it_names() {
    for (body, option) in [
        (
            "rpc Watch(M) returns (stream M) { option (ostrel.op) = { idempotency: {key_header: true} }; }",
            "idempotency key",
        ),
        (
            "rpc Watch(M) returns (stream M) { option (ostrel.op) = { idempotency: {key_field: \"id\"} }; }",
            "idempotency key",
        ),
        (
            "rpc Watch(M) returns (stream M) { option (ostrel.op) = { dispatch: BROADCAST }; }",
            "broadcast dispatch",
        ),
    ] {
        let source = format!("message M {{ string id = 1; }}\nservice Orders {{\n  {body}\n}}\n");

        assert_eq!(
            error_of(&source),
            ContractError::StreamingOpOption {
                op: op("acme.orders.v1.Orders/Watch"),
                option
            },
            "{body}"
        );
    }
}

#[test]
fn a_broadcast_op_is_a_broadcast() {
    let contract = contract_of(
        r"
message M {}
service Orders {
  rpc Create(M) returns (M) { option (ostrel.op) = { dispatch: BROADCAST }; }
  rpc Amend(M) returns (M);
}
",
    );

    assert!(contract.services()[0].ops()[0].is_broadcast());
    assert!(!contract.services()[0].ops()[1].is_broadcast());
}

#[test]
fn a_broadcast_service_default_reaches_every_op_of_the_service() {
    let contract = contract_of(
        r"
message M {}
service Orders {
  option (ostrel.service_defaults) = { dispatch: BROADCAST };
  rpc Create(M) returns (M);
}
",
    );

    assert!(contract.services()[0].ops()[0].is_broadcast());
}

#[test]
fn an_op_overrides_the_dispatch_of_its_service_defaults() {
    let contract = contract_of(
        r"
message M {}
service Orders {
  option (ostrel.service_defaults) = { dispatch: BROADCAST };
  rpc Create(M) returns (M) { option (ostrel.op) = { dispatch: UNICAST }; }
}
",
    );

    assert_eq!(contract.services()[0].ops().len(), 1);
}

#[test]
fn a_targeted_op_lets_the_caller_name_the_group() {
    let contract = contract_of(
        r"
message M {}
service Orders {
  rpc Create(M) returns (M) {
    option (ostrel.op) = { group_selection: { mode: TARGETED } };
  }
}
",
    );

    assert!(contract.services()[0].ops()[0].caller_targets_group());
}

#[test]
fn a_targeted_op_whose_policy_names_the_target_does_not_let_the_caller_name_it() {
    let contract = contract_of(
        r#"
message M {}
service Orders {
  rpc Create(M) returns (M) {
    option (ostrel.op) = { group_selection: { mode: TARGETED, target: "'eu'" } };
  }
}
"#,
    );

    assert!(!contract.services()[0].ops()[0].caller_targets_group());
}

#[test]
fn an_op_that_is_not_targeted_does_not_let_the_caller_name_a_group() {
    for selection in ["", "group_selection: { mode: ANY }"] {
        let contract = contract_of(&format!(
            "message M {{}}\nservice Orders {{\n  rpc Create(M) returns (M) {{ option (ostrel.op) = {{ {selection} }}; }}\n}}\n"
        ));

        assert!(!contract.services()[0].ops()[0].caller_targets_group());
    }
}

#[test]
fn a_targeted_service_default_reaches_every_op_of_the_service() {
    let contract = contract_of(
        r"
message M {}
service Orders {
  option (ostrel.service_defaults) = { group_selection: { mode: TARGETED } };
  rpc Create(M) returns (M);
}
",
    );

    assert!(contract.services()[0].ops()[0].caller_targets_group());
}

#[test]
fn an_op_without_idempotency_has_no_key_field() {
    assert!(
        contract_of(ONE_OP).services()[0].ops()[0]
            .key_field()
            .is_none()
    );
}

#[test]
fn a_key_field_resolves_to_the_scalar_it_names() {
    let contract = contract_of(
        r#"
message M { string order_id = 1; }
service Orders {
  rpc Create(M) returns (M) {
    option (ostrel.op) = { idempotency: { key_field: "order_id" } };
  }
}
"#,
    );

    let key = contract.services()[0].ops()[0]
        .key_field()
        .expect("the op has a key field");
    assert_eq!(key.path(), "order_id");
    assert_eq!(key.messages(), [] as [String; 0]);
    assert_eq!(key.leaf().name(), "order_id");
    assert_eq!(key.leaf().kind(), ScalarKind::Text);
    assert!(!key.leaf().has_explicit_presence());
}

#[test]
fn a_key_field_path_walks_the_singular_messages_it_names() {
    let contract = contract_of(
        r#"
message Line { bytes sku = 1; }
message Quote { Line line = 1; }
message M { Quote quote = 1; }
service Orders {
  rpc Create(M) returns (M) {
    option (ostrel.op) = { idempotency: { key_field: "quote.line.sku" } };
  }
}
"#,
    );

    let key = contract.services()[0].ops()[0]
        .key_field()
        .expect("the op has a key field");
    assert_eq!(key.messages(), ["quote", "line"]);
    assert_eq!(key.leaf().name(), "sku");
    assert_eq!(key.leaf().kind(), ScalarKind::Bytes);
}

#[test]
fn a_key_field_in_a_oneof_names_the_oneof_and_a_proto3_optional_does_not() {
    let contract = contract_of(
        r#"
message M { oneof choice { string order_id = 1; bytes token = 2; } optional string note = 3; }
service Orders {
  rpc Create(M) returns (M) { option (ostrel.op) = { idempotency: { key_field: "order_id" } }; }
  rpc Note(M) returns (M) { option (ostrel.op) = { idempotency: { key_field: "note" } }; }
}
"#,
    );

    let ops = contract.services()[0].ops();
    let in_oneof = ops[0].key_field().expect("a key field").leaf();
    let optional = ops[1].key_field().expect("a key field").leaf();
    assert_eq!(in_oneof.oneof(), Some("choice"));
    assert_eq!(optional.oneof(), None);
}

#[test]
fn a_key_field_says_where_each_field_of_its_path_sits_in_its_message() {
    let contract = contract_of(
        r#"
message Leaf { string id = 1; repeated string ids = 2; string ids_count = 3; }
message M { oneof via { Leaf leaf = 4; string other = 5; } Leaf plain = 6; repeated Leaf leaf_list = 7; }
service Orders {
  rpc ThroughOneof(M) returns (M) { option (ostrel.op) = { idempotency: { key_field: "leaf.id" } }; }
  rpc ThroughPlain(M) returns (M) { option (ostrel.op) = { idempotency: { key_field: "plain.ids_count" } }; }
  rpc Sibling(M) returns (M) { option (ostrel.op) = { idempotency: { key_field: "leaf.ids_count" } }; }
}
"#,
    );

    let ops = contract.services()[0].ops();
    let through_oneof = ops[0].key_field().expect("a key field");
    let through_plain = ops[1].key_field().expect("a key field");
    assert_eq!(through_oneof.places().len(), 1);
    assert_eq!(through_oneof.places()[0].number(), 4);
    assert_eq!(through_oneof.places()[0].oneof(), Some("via"));
    assert_eq!(through_oneof.places()[0].repeated_siblings(), ["leaf_list"]);
    assert_eq!(through_oneof.leaf().place().number(), 1);
    assert_eq!(through_oneof.leaf().place().oneof(), None);
    assert_eq!(through_oneof.leaf().place().repeated_siblings(), ["ids"]);
    assert_eq!(through_plain.places()[0].oneof(), None);
    assert_eq!(through_plain.leaf().place().number(), 3);
}

#[test]
fn a_key_field_of_every_allowed_kind_resolves() {
    for (declaration, kind, presence) in [
        ("string key = 1;", ScalarKind::Text, false),
        ("bytes key = 1;", ScalarKind::Bytes, false),
        ("uint64 key = 1;", ScalarKind::Integer, false),
        ("int32 key = 1;", ScalarKind::Integer, false),
        ("sfixed64 key = 1;", ScalarKind::Integer, false),
        ("optional string key = 1;", ScalarKind::Text, true),
        ("optional uint32 key = 1;", ScalarKind::Integer, true),
    ] {
        let contract = contract_of(&format!(
            r#"
message M {{ {declaration} }}
service Orders {{
  rpc Create(M) returns (M) {{
    option (ostrel.op) = {{ idempotency: {{ key_field: "key" }} }};
  }}
}}
"#
        ));

        let leaf = contract.services()[0].ops()[0]
            .key_field()
            .expect("the op has a key field")
            .leaf()
            .clone();
        assert_eq!(leaf.kind(), kind);
        assert_eq!(leaf.has_explicit_presence(), presence);
    }
}

#[test]
fn a_key_header_op_has_no_key_field() {
    let contract = contract_of(
        r"
message M {}
service Orders {
  rpc Create(M) returns (M) {
    option (ostrel.op) = { idempotency: { key_header: true } };
  }
}
",
    );

    assert!(contract.services()[0].ops()[0].key_field().is_none());
}

#[test]
fn an_op_takes_its_key_from_the_header_only_when_its_idempotency_says_so() {
    let contract = contract_of(
        r#"
message M { string order_id = 1; }
service Orders {
  rpc Header(M) returns (M) {
    option (ostrel.op) = { idempotency: { key_header: true } };
  }
  rpc Field(M) returns (M) {
    option (ostrel.op) = { idempotency: { key_field: "order_id" } };
  }
  rpc Neither(M) returns (M);
}
"#,
    );

    let takes: Vec<(&str, bool)> = contract.services()[0]
        .ops()
        .iter()
        .map(|op| (op.method(), op.takes_key_from_header()))
        .collect();
    assert_eq!(
        takes,
        [("Header", true), ("Field", false), ("Neither", false)]
    );
}

#[test]
fn an_op_inherits_the_header_key_of_its_service_defaults() {
    let contract = contract_of(
        r"
message M {}
service Orders {
  option (ostrel.service_defaults) = { idempotency: { key_header: true } };
  rpc Create(M) returns (M);
}
",
    );

    assert!(contract.services()[0].ops()[0].takes_key_from_header());
}

#[test]
fn a_key_field_can_be_empty_unless_it_is_an_integer_with_no_presence_to_lose() {
    for (declaration, path, can_be_empty) in [
        ("string key = 1;", "key", true),
        ("bytes key = 1;", "key", true),
        ("optional string key = 1;", "key", true),
        ("uint64 key = 1;", "key", false),
        ("sfixed64 key = 1;", "key", false),
        ("optional uint32 key = 1;", "key", true),
        ("Inner inner = 2;", "inner.key", true),
        ("int64 key = 1;", "key", false),
        ("sint32 key = 1;", "key", false),
        ("fixed32 key = 1;", "key", false),
        ("optional sint64 key = 1;", "key", true),
        ("Optional inner = 2;", "inner.key", true),
        ("Outer outer = 2;", "outer.inner.key", true),
    ] {
        let contract = contract_of(&format!(
            r#"
message Inner {{ uint64 key = 1; }}
message Optional {{ optional uint64 key = 1; }}
message Outer {{ Optional inner = 1; }}
message M {{ {declaration} }}
service Orders {{
  rpc Create(M) returns (M) {{
    option (ostrel.op) = {{ idempotency: {{ key_field: "{path}" }} }};
  }}
}}
"#
        ));

        let key = contract.services()[0].ops()[0]
            .key_field()
            .expect("the op has a key field");
        assert_eq!(key.can_be_empty(), can_be_empty, "{declaration} at {path}");
    }
}

#[test]
fn an_op_inherits_the_key_field_of_its_service_defaults() {
    let contract = contract_of(
        r#"
message M { string order_id = 1; }
service Orders {
  option (ostrel.service_defaults) = { idempotency: { key_field: "order_id" } };
  rpc Create(M) returns (M);
}
"#,
    );

    assert_eq!(
        contract.services()[0].ops()[0]
            .key_field()
            .expect("the op inherits the key field")
            .leaf()
            .name(),
        "order_id"
    );
}

#[test]
fn an_empty_key_field_is_refused() {
    assert_eq!(
        error_of(
            r#"
message M {}
service Orders {
  rpc Create(M) returns (M) {
    option (ostrel.op) = { idempotency: { key_field: "" } };
  }
}
"#
        ),
        ContractError::KeyField {
            op: op("acme.orders.v1.Orders/Create"),
            source: KeyFieldError::Empty
        }
    );
}

#[test]
fn a_key_field_with_an_empty_segment_is_refused() {
    assert_eq!(
        error_of(
            r#"
message M { string order_id = 1; }
service Orders {
  rpc Create(M) returns (M) {
    option (ostrel.op) = { idempotency: { key_field: "order_id." } };
  }
}
"#
        ),
        ContractError::KeyField {
            op: op("acme.orders.v1.Orders/Create"),
            source: KeyFieldError::EmptySegment {
                path: "order_id.".to_owned()
            }
        }
    );
}

#[test]
fn a_key_field_that_names_no_field_is_refused() {
    assert_eq!(
        error_of(
            r#"
message M { string order_id = 1; }
service Orders {
  rpc Create(M) returns (M) {
    option (ostrel.op) = { idempotency: { key_field: "customer_id" } };
  }
}
"#
        ),
        ContractError::KeyField {
            op: op("acme.orders.v1.Orders/Create"),
            source: KeyFieldError::FieldUnknown {
                message: "acme.orders.v1.M".to_owned(),
                field: "customer_id".to_owned()
            }
        }
    );
}

#[test]
fn a_repeated_or_mapped_key_field_is_refused() {
    for (declaration, field) in [
        ("repeated string key = 1;", "key"),
        ("map<string, string> key = 1;", "key"),
    ] {
        assert_eq!(
            error_of(&format!(
                r#"
message M {{ {declaration} }}
service Orders {{
  rpc Create(M) returns (M) {{
    option (ostrel.op) = {{ idempotency: {{ key_field: "key" }} }};
  }}
}}
"#
            )),
            ContractError::KeyField {
                op: op("acme.orders.v1.Orders/Create"),
                source: KeyFieldError::NotSingular {
                    field: field.to_owned()
                }
            }
        );
    }
}

#[test]
fn a_key_field_path_through_a_scalar_is_refused() {
    assert_eq!(
        error_of(
            r#"
message M { string order_id = 1; }
service Orders {
  rpc Create(M) returns (M) {
    option (ostrel.op) = { idempotency: { key_field: "order_id.inner" } };
  }
}
"#
        ),
        ContractError::KeyField {
            op: op("acme.orders.v1.Orders/Create"),
            source: KeyFieldError::NotAMessage {
                field: "order_id".to_owned()
            }
        }
    );
}

#[test]
fn a_key_field_of_a_kind_that_is_no_key_is_refused() {
    for declaration in ["bool key = 1;", "double key = 1;", "M2 key = 1;"] {
        assert_eq!(
            error_of(&format!(
                r#"
message M2 {{}}
message M {{ {declaration} }}
service Orders {{
  rpc Create(M) returns (M) {{
    option (ostrel.op) = {{ idempotency: {{ key_field: "key" }} }};
  }}
}}
"#
            )),
            ContractError::KeyField {
                op: op("acme.orders.v1.Orders/Create"),
                source: KeyFieldError::NotAKey {
                    field: "key".to_owned()
                }
            }
        );
    }
}

#[test]
fn a_contract_embeds_the_canonical_descriptor_set_the_registry_would_hash() {
    let request = orders_request(ONE_OP);
    let registrys =
        canonicalize(request.descriptor_set()).expect("the descriptor set canonicalises");

    let contract = Contract::of_request(&request).expect("the contract reads");

    assert_eq!(contract.descriptor_set(), &registrys);
    assert_eq!(
        contract.descriptor_set().content_hash(),
        registrys.content_hash()
    );
}

#[test]
fn a_request_with_nothing_to_generate_is_refused() {
    let request = Request::of(
        Vec::new(),
        PARAMETER.to_owned(),
        &orders_descriptor_set(ONE_OP),
    );

    assert_eq!(
        Contract::of_request(&request),
        Err(ContractError::NothingToGenerate)
    );
}

#[test]
fn a_file_to_generate_that_the_request_does_not_carry_is_refused() {
    let request = Request::of(
        vec![
            ORDERS_FILE.to_owned(),
            "acme/orders/v1/missing.proto".to_owned(),
        ],
        PARAMETER.to_owned(),
        &orders_descriptor_set(ONE_OP),
    );

    assert_eq!(
        Contract::of_request(&request),
        Err(ContractError::FileNotInRequest {
            file: "acme/orders/v1/missing.proto".to_owned()
        })
    );
}

#[test]
fn a_file_without_a_package_is_no_contract() {
    assert_eq!(
        Contract::of_request(&request_of(
            &[("loose.proto", r#"syntax = "proto3"; message M {}"#)],
            "lang=rust,rust_messages_path=crate::pb",
        ))
        .expect_err("a file without a package is refused"),
        ContractError::FileWithoutPackage {
            file: "loose.proto".to_owned()
        }
    );
}

#[test]
fn a_package_without_a_major_version_is_no_contract() {
    let error = Contract::of_request(&request_of(
        &[(
            "acme/orders/orders.proto",
            r#"syntax = "proto3"; package acme.orders; message M {}"#,
        )],
        "lang=rust,rust_messages_path=crate::pb",
    ))
    .expect_err("a package without a major version is refused");

    assert_eq!(
        error.to_string(),
        "the package `acme.orders` of `acme/orders/orders.proto` is no contract: contract package \
         must end with a major version segment such as `v1` or `v2beta1`, found `orders`"
    );
}

#[test]
fn a_contract_without_an_op_is_refused() {
    assert_eq!(
        error_of("message M {}\n"),
        ContractError::NoOps {
            package: "acme.orders.v1".parse().expect("the test package is valid")
        }
    );
}

#[test]
fn a_descriptor_set_that_does_not_link_is_refused() {
    let request = Request::of(
        vec!["broken.proto".to_owned()],
        PARAMETER.to_owned(),
        &FileDescriptorSet {
            file: vec![prost_types::FileDescriptorProto {
                name: Some("broken.proto".to_owned()),
                package: Some("acme.orders.v1".to_owned()),
                dependency: vec!["absent.proto".to_owned()],
                ..prost_types::FileDescriptorProto::default()
            }],
        }
        .encode_to_vec(),
    );

    let error = Contract::of_request(&request).expect_err("a set that does not link is refused");

    assert!(
        error
            .to_string()
            .starts_with("the request's files do not link: "),
        "{error}"
    );
}

#[test]
fn every_contract_error_says_what_to_change() {
    assert_eq!(
        ContractError::NothingToGenerate.to_string(),
        "the request names no file to generate"
    );
    assert_eq!(
        ContractError::FileNotInRequest {
            file: "a.proto".to_owned()
        }
        .to_string(),
        "the request names `a.proto` to generate but does not carry its descriptor"
    );
    assert_eq!(
        ContractError::FileWithoutPackage {
            file: "a.proto".to_owned()
        }
        .to_string(),
        "`a.proto` declares no package, so it belongs to no contract"
    );
    assert_eq!(
        ContractError::MoreThanOneContract {
            packages: vec!["acme.a.v1".to_owned(), "acme.b.v1".to_owned()]
        }
        .to_string(),
        "the files to generate belong to the contracts `acme.a.v1`, `acme.b.v1`; generate one \
         contract per invocation"
    );
    assert_eq!(
        ContractError::NoOps {
            package: "acme.orders.v1".parse().expect("the test package is valid")
        }
        .to_string(),
        "the contract `acme.orders.v1` declares no service with an rpc"
    );
    assert_eq!(
        ContractError::StreamingOpOption {
            op: op("acme.orders.v1.Orders/Watch"),
            option: "idempotency key"
        }
        .to_string(),
        "`acme.orders.v1.Orders/Watch` is a streaming op, which has no idempotency key: a stream is \
         never retried or deduplicated"
    );
    assert_eq!(
        ContractError::TypeOutsideContract {
            op: op("acme.orders.v1.Orders/Create"),
            type_name: "acme.common.v1.Problem".to_owned()
        }
        .to_string(),
        "`acme.orders.v1.Orders/Create` names the type `acme.common.v1.Problem` of another package, \
         which the generated stub cannot reach"
    );
    assert_eq!(
        ContractError::DeclaredErrorUnknown {
            op: op("acme.orders.v1.Orders/Create"),
            type_name: "acme.orders.v1.Missing".to_owned()
        }
        .to_string(),
        "`acme.orders.v1.Orders/Create` declares the error `acme.orders.v1.Missing`, which is no \
         message type of the contract"
    );
    assert_eq!(
        ContractError::DuplicateDeclaredError {
            op: op("acme.orders.v1.Orders/Create"),
            type_name: "acme.orders.v1.InsufficientStock".to_owned()
        }
        .to_string(),
        "`acme.orders.v1.Orders/Create` declares the error `acme.orders.v1.InsufficientStock` more \
         than once"
    );
    assert_eq!(
        ContractError::KeyField {
            op: op("acme.orders.v1.Orders/Create"),
            source: KeyFieldError::Empty
        }
        .to_string(),
        "the idempotency key field of `acme.orders.v1.Orders/Create` is no field path: it is empty"
    );
}

#[test]
fn every_key_field_error_says_what_to_change() {
    assert_eq!(KeyFieldError::Empty.to_string(), "it is empty");
    assert_eq!(
        KeyFieldError::EmptySegment {
            path: "a..b".to_owned()
        }
        .to_string(),
        "`a..b` has an empty segment"
    );
    assert_eq!(
        KeyFieldError::FieldUnknown {
            message: "acme.orders.v1.M".to_owned(),
            field: "customer_id".to_owned()
        }
        .to_string(),
        "`acme.orders.v1.M` has no field `customer_id`"
    );
    assert_eq!(
        KeyFieldError::NotSingular {
            field: "key".to_owned()
        }
        .to_string(),
        "`key` is repeated or a map, and an idempotency key is a single value"
    );
    assert_eq!(
        KeyFieldError::NotAMessage {
            field: "order_id".to_owned()
        }
        .to_string(),
        "`order_id` is no message, so the path cannot continue through it"
    );
    assert_eq!(
        KeyFieldError::NotAKey {
            field: "key".to_owned()
        }
        .to_string(),
        "`key` is no string, bytes or integer field"
    );
}

#[test]
fn two_files_of_one_package_are_one_contract() {
    let orders =
        format!("{ORDERS_HEADER}message M {{}}\nservice Orders {{ rpc Create(M) returns (M); }}\n");
    let quotes =
        format!("{ORDERS_HEADER}message Q {{}}\nservice Quotes {{ rpc Quote(Q) returns (Q); }}\n");
    let files = [
        (ORDERS_FILE, orders.as_str()),
        ("acme/orders/v1/quotes.proto", quotes.as_str()),
    ];

    let contract = Contract::of_request(&Request::of(
        files.iter().map(|(name, _)| (*name).to_owned()).collect(),
        PARAMETER.to_owned(),
        &descriptor_set_of(&files),
    ))
    .expect("one package is one contract");

    assert_eq!(contract.package().as_str(), "acme.orders.v1");
    let services: Vec<&str> = contract.services().iter().map(Service::name).collect();
    assert_eq!(services, ["Orders", "Quotes"]);
}

#[test]
fn an_op_and_its_service_defaults_merge_group_selection_field_by_field() {
    let contract = contract_of(
        r#"
message M {}
service Orders {
  option (ostrel.service_defaults) = { group_selection: { target: "'eu'" } };
  rpc Create(M) returns (M) {
    option (ostrel.op) = { group_selection: { mode: TARGETED } };
  }
}
"#,
    );

    assert!(!contract.services()[0].ops()[0].caller_targets_group());
}

#[test]
fn service_defaults_that_do_not_read_as_op_options_are_refused() {
    let error = Contract::of_request(&Request::of(
        vec![ORDERS_FILE.to_owned()],
        PARAMETER.to_owned(),
        &descriptor_set_of(&[
            ("ostrel/options.proto", FOREIGN_OPTIONS),
            (ORDERS_FILE, FOREIGN_SERVICE_DEFAULTS),
        ]),
    ))
    .expect_err("options that do not read are refused");

    assert_eq!(error.to_string(), SERVICE_DEFAULTS_DO_NOT_READ);
}

#[test]
fn op_options_that_do_not_read_are_refused() {
    let error = Contract::of_request(&Request::of(
        vec![ORDERS_FILE.to_owned()],
        PARAMETER.to_owned(),
        &descriptor_set_of(&[
            ("ostrel/options.proto", FOREIGN_OPTIONS),
            (ORDERS_FILE, FOREIGN_OP_OPTIONS),
        ]),
    ))
    .expect_err("options that do not read are refused");

    assert_eq!(error.to_string(), OP_OPTIONS_DO_NOT_READ);
}

#[test]
fn an_op_inherits_the_group_selection_mode_of_its_service_defaults() {
    let contract = contract_of(
        r#"
message M {}
service Orders {
  option (ostrel.service_defaults) = { group_selection: { mode: TARGETED } };
  rpc Create(M) returns (M) {
    option (ostrel.op) = { group_selection: { preferred: ["eu"] } };
  }
}
"#,
    );

    assert!(contract.services()[0].ops()[0].caller_targets_group());
}

#[test]
fn an_op_that_sets_an_idempotency_window_keeps_the_key_field_of_its_service_defaults() {
    let contract = contract_of(
        r#"
message M { string order_id = 1; }
service Orders {
  option (ostrel.service_defaults) = { idempotency: { key_field: "order_id" } };
  rpc Create(M) returns (M) {
    option (ostrel.op) = { idempotency: { window: "1h" } };
  }
}
"#,
    );

    assert_eq!(
        contract.services()[0].ops()[0]
            .key_field()
            .expect("the op inherits the key field")
            .path(),
        "order_id"
    );
}

#[test]
fn an_op_that_names_its_own_target_keeps_it_over_its_service_defaults() {
    let contract = contract_of(
        r#"
message M {}
service Orders {
  option (ostrel.service_defaults) = { group_selection: { mode: TARGETED } };
  rpc Create(M) returns (M) {
    option (ostrel.op) = { group_selection: { target: "'eu'" } };
  }
}
"#,
    );

    assert!(!contract.services()[0].ops()[0].caller_targets_group());
}

#[test]
fn a_service_whose_name_is_no_protobuf_identifier_is_no_op() {
    let request = Request::of(
        vec!["handmade.proto".to_owned()],
        PARAMETER.to_owned(),
        &FileDescriptorSet {
            file: vec![prost_types::FileDescriptorProto {
                name: Some("handmade.proto".to_owned()),
                package: Some("acme.orders.v1".to_owned()),
                message_type: vec![prost_types::DescriptorProto {
                    name: Some("M".to_owned()),
                    ..prost_types::DescriptorProto::default()
                }],
                service: vec![prost_types::ServiceDescriptorProto {
                    name: Some("Bad Name".to_owned()),
                    method: vec![prost_types::MethodDescriptorProto {
                        name: Some("Create".to_owned()),
                        input_type: Some(".acme.orders.v1.M".to_owned()),
                        output_type: Some(".acme.orders.v1.M".to_owned()),
                        ..prost_types::MethodDescriptorProto::default()
                    }],
                    ..prost_types::ServiceDescriptorProto::default()
                }],
                syntax: Some("proto3".to_owned()),
                ..prost_types::FileDescriptorProto::default()
            }],
        }
        .encode_to_vec(),
    );

    assert_eq!(
        Contract::of_request(&request),
        Err(ContractError::NotAnOp {
            package: "acme.orders.v1".parse().expect("the test package is valid"),
            service: "Bad Name".to_owned(),
            method: "Create".to_owned(),
            source: OpIdError::InvalidService {
                service: "Bad Name".to_owned()
            },
        })
    );
}

#[test]
fn a_contract_knows_the_file_that_declares_each_message_it_names() {
    let contract = contract_of(ONE_OP);

    let op = &contract.services()[0].ops()[0];
    assert_eq!(op.request_type().file(), ORDERS_FILE);
    assert_eq!(op.response_type().file(), ORDERS_FILE);
}

#[test]
fn a_message_of_a_second_file_of_the_package_knows_its_own_file() {
    let request = request_of(
        &[
            (
                "acme/orders/v1/orders.proto",
                &format!(
                    "{ORDERS_HEADER}import \"acme/orders/v1/types.proto\";\n\
                     service Orders {{ rpc Create(Item) returns (Item); }}"
                ),
            ),
            (
                "acme/orders/v1/types.proto",
                "syntax = \"proto3\"; package acme.orders.v1; message Item {}",
            ),
        ],
        PARAMETER,
    );

    let contract = Contract::of_request(&request).expect("the contract reads");

    let op = &contract.services()[0].ops()[0];
    assert_eq!(op.request_type().file(), "acme/orders/v1/types.proto");
}

#[test]
fn a_source_file_carries_the_java_options_protoc_reads_to_place_its_messages() {
    let contract = contract_of(
        r#"
option java_package = "io.acme.orders";
option java_outer_classname = "OrdersProto";
option java_multiple_files = true;
message M {}
enum Colour { COLOUR_UNSPECIFIED = 0; }
service Orders { rpc Create(M) returns (M); }
"#,
    );

    let source = &contract.sources()[0];
    assert_eq!(source.name(), ORDERS_FILE);
    assert_eq!(source.java_package(), Some("io.acme.orders"));
    assert_eq!(source.java_outer_classname(), Some("OrdersProto"));
    assert!(source.java_multiple_files());
    assert_eq!(source.top_level_types(), ["M", "Colour"]);
    assert_eq!(
        source.names_the_outer_class_cannot_take(),
        ["M", "Colour", "Orders"]
    );
}

#[test]
fn a_source_file_without_java_options_has_none() {
    let contract = contract_of(ONE_OP);

    let source = &contract.sources()[0];
    assert_eq!(source.java_package(), None);
    assert_eq!(source.java_outer_classname(), None);
    assert!(!source.java_multiple_files());
}

#[test]
fn an_empty_java_package_option_is_no_package() {
    let contract = contract_of(
        "option java_package = \"\";\nmessage M {}\nservice Orders { rpc Create(M) returns (M); }",
    );

    assert_eq!(contract.sources()[0].java_package(), None);
}

#[test]
fn only_the_files_of_the_contract_package_are_its_sources() {
    let request = request_of(
        &[(
            ORDERS_FILE,
            &format!(
                "{ORDERS_HEADER}message M {{}}\nservice Orders {{ rpc Create(M) returns (M); }}"
            ),
        )],
        PARAMETER,
    );

    let contract = Contract::of_request(&request).expect("the contract reads");

    let names: Vec<&str> = contract.sources().iter().map(SourceFile::name).collect();
    assert_eq!(names, [ORDERS_FILE]);
}

#[test]
fn every_op_has_the_shape_its_pattern_and_dispatch_give_it() {
    let contract = contract_of(
        r"
message M {}
service Orders {
  rpc Create(M) returns (M);
  rpc Announce(M) returns (M) { option (ostrel.op) = { dispatch: BROADCAST }; }
  rpc Watch(M) returns (stream M) { option (ostrel.op) = { retry: {max_attempts: 1} }; }
  rpc Sync(stream M) returns (M) { option (ostrel.op) = { retry: {max_attempts: 1} }; }
  rpc Chat(stream M) returns (stream M) { option (ostrel.op) = { retry: {max_attempts: 1} }; }
}
",
    );

    let shapes: Vec<Shape> = contract.services()[0].ops().iter().map(Op::shape).collect();
    assert_eq!(
        shapes,
        [
            Shape::Unary,
            Shape::Broadcast,
            Shape::RequestStream,
            Shape::StreamRequest,
            Shape::Channel
        ]
    );
}

/// `protoc` accepts two fields of one message whose camel-cased names are the same -- in proto3 only where
/// their JSON names differ, in proto2 always -- and writes their Java accessors with the field number after
/// the name (`getV2Key1`, `getV2Key2`), which a stub cannot name. The pair is refused whatever the syntax,
/// and with one message, because the syntax is no business of the caller who reads it.
#[test]
fn two_fields_of_one_message_whose_camel_case_names_are_the_same_are_refused_in_every_syntax() {
    for syntax in ["proto3", "proto2"] {
        for (first, second) in [("v2key", "v2_key"), ("foo", "Foo"), ("order_id", "orderID")] {
            let request = request_with_a_clashing_pair(syntax, first, second);

            let error = Contract::of_request(&request)
                .err()
                .unwrap_or_else(|| panic!("`{first}` beside `{second}` is refused in {syntax}"));

            assert_eq!(
                error.to_string(),
                format!(
                    "the request's files do not link: camel-case name of field '{first}' conflicts with field '{second}'"
                ),
                "{syntax}"
            );
        }
    }
}

/// The pair is refused wherever it is: a message nested in another is a message of the contract too.
#[test]
fn two_fields_of_a_nested_message_whose_camel_case_names_are_the_same_are_refused_in_every_syntax()
{
    for syntax in ["proto3", "proto2"] {
        let request = request_with_a_clashing_pair_nested(syntax, "v2key", "v2_key");

        let error = Contract::of_request(&request)
            .err()
            .unwrap_or_else(|| panic!("a nested clash is refused in {syntax}"));

        assert_eq!(
            error.to_string(),
            "the request's files do not link: camel-case name of field 'v2key' conflicts with field 'v2_key'",
            "{syntax}"
        );
    }
}

/// Two fields of one message whose camel-cased names differ are two accessors of their own, and a pair in
/// two different messages is no pair at all.
#[test]
fn fields_whose_camel_case_names_differ_and_a_pair_split_over_two_messages_are_read() {
    for syntax in ["proto3", "proto2"] {
        for (first, second) in [("v2key", "v3_key"), ("order_id", "order_ref")] {
            Contract::of_request(&request_with_a_clashing_pair(syntax, first, second))
                .unwrap_or_else(|error| {
                    panic!("`{first}` beside `{second}` reads in {syntax}: {error}")
                });
        }
        Contract::of_request(&request_with_a_pair_split_over_two_messages(
            syntax, "v2key", "v2_key",
        ))
        .unwrap_or_else(|error| {
            panic!("a pair split over two messages reads in {syntax}: {error}")
        });
    }
}

/// The rule is the descriptor pool's own, which is protobuf's: the underscores are dropped and the rest is
/// compared without case. It was read off the pool, not off its source: each of these pairs is refused in
/// proto3 by the pool alone, and the plugin now refuses it in proto2 as well.
#[test]
fn the_camel_case_name_two_fields_cannot_share_is_the_name_without_underscores_and_without_case() {
    for (first, second) in [("ab_c", "a_bc"), ("foo", "FOO"), ("ab", "a_b")] {
        for syntax in ["proto3", "proto2"] {
            let error = Contract::of_request(&request_with_a_clashing_pair(syntax, first, second))
                .err()
                .unwrap_or_else(|| panic!("`{first}` beside `{second}` is refused in {syntax}"));

            assert_eq!(
                error.to_string(),
                format!(
                    "the request's files do not link: camel-case name of field '{first}' conflicts with field '{second}'"
                ),
                "{syntax}"
            );
        }
    }
}
