use ostrel_config::OpPolicyDefaults;
use ostrel_gateway_proto::ostrel as proto;
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::FILE_DESCRIPTOR_SET;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use prost_reflect::prost::DecodeError;
use prost_reflect::prost_types::{
    DescriptorProto, FileDescriptorProto, FileDescriptorSet, MethodDescriptorProto,
    ServiceDescriptorProto,
};
use prost_reflect::{DescriptorPool, DynamicMessage};

use super::*;
use crate::breaking_changes::test_support::{cluster_policy, cluster_policy_with, contract, path};
use crate::contract_descriptor::test_support::{
    ORDERS_FILE, op, orders_pool, orders_source, package, pool_of,
};

fn unary(request: &str, response: &str, dispatch: Dispatch) -> ContractOp {
    ContractOp {
        request: request.to_owned(),
        response: response.to_owned(),
        exchange_pattern: ExchangePattern::RequestResponse,
        dispatch,
        declared_errors: Vec::new(),
    }
}

#[test]
fn reads_every_op_of_the_package_in_op_id_order() {
    let contract = contract(
        r"
message Order {}
service Orders {
  rpc Create(Order) returns (Order);
  rpc Cancel(Order) returns (Order);
}
service Audit { rpc Record(Order) returns (Order); }
",
    );

    assert_eq!(
        contract.ops().cloned().collect::<Vec<_>>(),
        vec![
            op("acme.orders.v1.Audit/Record"),
            op("acme.orders.v1.Orders/Cancel"),
            op("acme.orders.v1.Orders/Create"),
        ]
    );
}

#[test]
fn services_of_dependency_packages_are_not_ops() {
    let pool = pool_of(&[
        (
            "acme/common/v1/common.proto",
            r#"
syntax = "proto3";
package acme.common.v1;
message Money { int64 units = 1; }
service Ledger { rpc Book(Money) returns (Money); }
"#,
        ),
        (
            ORDERS_FILE,
            &orders_source(
                r#"
import "acme/common/v1/common.proto";
service Orders { rpc Create(acme.common.v1.Money) returns (acme.common.v1.Money); }
"#,
            ),
        ),
    ]);

    let contract = ContractDescriptors::read(pool, &package(), &cluster_policy()).unwrap();

    assert_eq!(
        contract.ops().cloned().collect::<Vec<_>>(),
        vec![op("acme.orders.v1.Orders/Create")]
    );
}

#[test]
fn op_has_its_request_and_response_type_names() {
    let contract = contract(
        r"
message CreateRequest {}
message CreateResponse {}
service Orders { rpc Create(CreateRequest) returns (CreateResponse); }
",
    );

    assert_eq!(
        contract.op(&op("acme.orders.v1.Orders/Create")),
        Some(&unary(
            "acme.orders.v1.CreateRequest",
            "acme.orders.v1.CreateResponse",
            Dispatch::Unicast
        ))
    );
}

#[test]
fn exchange_pattern_follows_the_stream_keywords() {
    let contract = contract(
        r"
message M {}
service Orders {
  rpc Unary(M) returns (M);
  rpc Download(M) returns (stream M);
  rpc Upload(stream M) returns (M);
  rpc Chat(stream M) returns (stream M);
}
",
    );
    let pattern = |name: &str| {
        contract
            .op(&op(&format!("acme.orders.v1.Orders/{name}")))
            .unwrap()
            .exchange_pattern
    };

    assert_eq!(
        [
            pattern("Unary"),
            pattern("Download"),
            pattern("Upload"),
            pattern("Chat")
        ],
        [
            ExchangePattern::RequestResponse,
            ExchangePattern::RequestStream,
            ExchangePattern::StreamRequest,
            ExchangePattern::Channel,
        ]
    );
}

#[test]
fn dispatch_is_unicast_without_any_option() {
    let contract = contract("message M {}\nservice Orders { rpc Create(M) returns (M); }");

    assert_eq!(
        contract
            .op(&op("acme.orders.v1.Orders/Create"))
            .unwrap()
            .dispatch,
        Dispatch::Unicast
    );
}

#[test]
fn dispatch_follows_the_cluster_default() {
    let defaults = OpPolicyDefaults {
        dispatch: Some(Dispatch::Broadcast),
        ..OpPolicyDefaults::default()
    };

    let contract = ContractDescriptors::read(
        orders_pool("message M {}\nservice Orders { rpc Create(M) returns (M); }"),
        &package(),
        &cluster_policy_with(&defaults),
    )
    .unwrap();

    assert_eq!(
        contract
            .op(&op("acme.orders.v1.Orders/Create"))
            .unwrap()
            .dispatch,
        Dispatch::Broadcast
    );
}

#[test]
fn dispatch_follows_the_service_defaults_and_the_op_options() {
    let contract = contract(
        r"
message M {}
service Orders {
  option (ostrel.service_defaults) = { dispatch: BROADCAST };
  rpc Inherited(M) returns (M);
  rpc Overridden(M) returns (M) { option (ostrel.op) = { dispatch: UNICAST }; }
}
",
    );
    let dispatch = |name: &str| {
        contract
            .op(&op(&format!("acme.orders.v1.Orders/{name}")))
            .unwrap()
            .dispatch
    };

    assert_eq!(
        (dispatch("Inherited"), dispatch("Overridden")),
        (Dispatch::Broadcast, Dispatch::Unicast)
    );
}

#[test]
fn declared_errors_are_the_effective_errors_option() {
    let contract = contract(
        r#"
message M {}
message OrderAlreadyExists {}
service Orders {
  option (ostrel.service_defaults) = { errors: ["acme.orders.v1.OrderAlreadyExists"] };
  rpc Create(M) returns (M);
  rpc Cancel(M) returns (M) { option (ostrel.op) = { errors: ["NotFound"] }; }
}
"#,
    );
    let errors = |name: &str| {
        contract
            .op(&op(&format!("acme.orders.v1.Orders/{name}")))
            .unwrap()
            .declared_errors
            .clone()
    };

    assert_eq!(
        (errors("Create"), errors("Cancel")),
        (
            vec!["acme.orders.v1.OrderAlreadyExists".to_owned()],
            vec!["NotFound".to_owned()]
        )
    );
}

#[test]
fn options_are_read_by_field_number_whatever_the_contract_calls_the_extension() {
    let pool = pool_of(&[
        (
            "vendored/options.proto",
            r#"
syntax = "proto3";
package vendored;
import "google/protobuf/descriptor.proto";
enum Dispatch { DISPATCH_UNSPECIFIED = 0; UNICAST = 1; BROADCAST = 2; }
message Op { Dispatch dispatch = 1; }
extend google.protobuf.MethodOptions { Op op = 50100; }
"#,
        ),
        (
            ORDERS_FILE,
            r#"
syntax = "proto3";
package acme.orders.v1;
import "vendored/options.proto";
message M {}
service Orders { rpc Create(M) returns (M) { option (vendored.op) = { dispatch: BROADCAST }; } }
"#,
        ),
    ]);

    let contract = ContractDescriptors::read(pool, &package(), &cluster_policy()).unwrap();

    assert_eq!(
        contract
            .op(&op("acme.orders.v1.Orders/Create"))
            .unwrap()
            .dispatch,
        Dispatch::Broadcast
    );
}

#[test]
fn rejects_op_options_that_do_not_resolve_to_a_policy() {
    let pool = orders_pool(
        r#"
message M {}
service Orders { rpc Create(M) returns (M) { option (ostrel.op) = { timeout: "soon" }; } }
"#,
    );
    let create = op("acme.orders.v1.Orders/Create");
    let expected_source = cluster_policy()
        .resolve(
            &create,
            Some(&proto::OpOptions::default()),
            Some(&proto::OpOptions {
                timeout: Some("soon".to_owned()),
                ..proto::OpOptions::default()
            }),
        )
        .unwrap_err();

    assert_eq!(
        ContractDescriptors::read(pool, &package(), &cluster_policy()).unwrap_err(),
        ReadContractError::InvalidOptions {
            op: create,
            source: expected_source,
        }
    );
}

#[test]
fn rejects_service_defaults_that_do_not_decode() {
    let pool = pool_of(&[
        (
            "vendored/options.proto",
            r#"
syntax = "proto3";
package vendored;
import "google/protobuf/descriptor.proto";
extend google.protobuf.ServiceOptions { string service_defaults = 50101; }
"#,
        ),
        (
            ORDERS_FILE,
            r#"
syntax = "proto3";
package acme.orders.v1;
import "vendored/options.proto";
message M {}
service Orders {
  option (vendored.service_defaults) = "abc";
  rpc Create(M) returns (M);
}
"#,
        ),
    ]);

    let error = ContractDescriptors::read(pool, &package(), &cluster_policy()).unwrap_err();

    assert_eq!(
        (&error, error.to_string()),
        (
            &ReadContractError::UndecodableOptions {
                path: path("acme.orders.v1.Orders"),
                source: undecodable_abc(),
            },
            format!(
                "the Ostrel options of acme.orders.v1.Orders do not decode: {}",
                undecodable_abc()
            )
        )
    );
}

#[test]
fn rejects_op_options_that_do_not_decode() {
    let pool = pool_of(&[
        (
            "vendored/options.proto",
            r#"
syntax = "proto3";
package vendored;
import "google/protobuf/descriptor.proto";
extend google.protobuf.MethodOptions { string op = 50100; }
"#,
        ),
        (
            ORDERS_FILE,
            r#"
syntax = "proto3";
package acme.orders.v1;
import "vendored/options.proto";
message M {}
service Orders { rpc Create(M) returns (M) { option (vendored.op) = "abc"; } }
"#,
        ),
    ]);

    assert_eq!(
        ContractDescriptors::read(pool, &package(), &cluster_policy()).unwrap_err(),
        ReadContractError::UndecodableOptions {
            path: path("acme.orders.v1.Orders/Create"),
            source: undecodable_abc(),
        }
    );
}

/// The error of decoding the string `abc` as a dynamic `ostrel.OpOptions` message.
fn undecodable_abc() -> DecodeError {
    let ostrel = DescriptorPool::decode(FILE_DESCRIPTOR_SET).unwrap();
    DynamicMessage::decode(
        ostrel.get_message_by_name("ostrel.OpOptions").unwrap(),
        b"abc".as_slice(),
    )
    .unwrap_err()
}

#[test]
fn rejects_a_method_name_that_is_not_an_op_name() {
    let set = FileDescriptorSet {
        file: vec![FileDescriptorProto {
            name: Some(ORDERS_FILE.to_owned()),
            package: Some("acme.orders.v1".to_owned()),
            syntax: Some("proto3".to_owned()),
            message_type: vec![DescriptorProto {
                name: Some("M".to_owned()),
                ..DescriptorProto::default()
            }],
            service: vec![ServiceDescriptorProto {
                name: Some("Orders".to_owned()),
                method: vec![MethodDescriptorProto {
                    name: Some("Create-Order".to_owned()),
                    input_type: Some(".acme.orders.v1.M".to_owned()),
                    output_type: Some(".acme.orders.v1.M".to_owned()),
                    ..MethodDescriptorProto::default()
                }],
                ..ServiceDescriptorProto::default()
            }],
            ..FileDescriptorProto::default()
        }],
    };
    let pool = DescriptorPool::from_file_descriptor_set(set).unwrap();

    let error = ContractDescriptors::read(pool, &package(), &cluster_policy()).unwrap_err();

    assert_eq!(
        (&error, error.to_string()),
        (
            &ReadContractError::InvalidOpId {
                name: "acme.orders.v1.Orders/Create-Order".to_owned(),
                source: OpIdError::InvalidMethod {
                    method: "Create-Order".to_owned()
                },
            },
            format!(
                "acme.orders.v1.Orders/Create-Order is not an OpId: {}",
                OpIdError::InvalidMethod {
                    method: "Create-Order".to_owned()
                }
            )
        )
    );
}

#[test]
fn invalid_options_error_names_the_op() {
    let create = op("acme.orders.v1.Orders/Create");
    let source = cluster_policy()
        .resolve(
            &create,
            None,
            Some(&proto::OpOptions {
                timeout: Some("soon".to_owned()),
                ..proto::OpOptions::default()
            }),
        )
        .unwrap_err();
    let error = ReadContractError::InvalidOptions {
        op: create,
        source: source.clone(),
    };

    assert_eq!(
        error.to_string(),
        format!("the Op Policy of acme.orders.v1.Orders/Create does not resolve: {source}")
    );
}
