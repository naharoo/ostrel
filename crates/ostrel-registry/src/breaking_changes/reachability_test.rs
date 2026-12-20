use ostrel_gateway_proto::identifiers::OpId;

use super::*;
use crate::breaking_changes::ContractDescriptors;
use crate::breaking_changes::test_support::{cluster_policy, contract};
use crate::contract_descriptor::test_support::{ORDERS_FILE, op, orders_source, package, pool_of};

fn reachable_from_all_ops(contract: &ContractDescriptors) -> (Vec<String>, Vec<String>) {
    let ops: Vec<OpId> = contract.ops().cloned().collect();
    let reachable = reachable_types(contract, &ops);
    (
        reachable.messages.keys().cloned().collect(),
        reachable.enums.keys().cloned().collect(),
    )
}

#[test]
fn request_and_response_are_reachable() {
    let contract = contract(
        r"
message CreateRequest {}
message CreateResponse {}
message Unused {}
service Orders { rpc Create(CreateRequest) returns (CreateResponse); }
",
    );

    assert_eq!(
        reachable_from_all_ops(&contract),
        (
            vec![
                "acme.orders.v1.CreateRequest".to_owned(),
                "acme.orders.v1.CreateResponse".to_owned()
            ],
            Vec::new()
        )
    );
}

#[test]
fn field_types_are_reachable_transitively_including_map_values_and_nested_types() {
    let contract = contract(
        r"
enum State { STATE_UNSPECIFIED = 0; }
enum Priority { PRIORITY_UNSPECIFIED = 0; }
message Line { Money price = 1; }
message Money { int64 units = 1; }
message Order {
  message Note { string text = 1; }
  repeated Line lines = 1;
  map<string, Priority> priorities = 2;
  State state = 3;
  Note note = 4;
  Order parent = 5;
}
message Unused { State state = 1; }
service Orders { rpc Create(Order) returns (Order); }
",
    );

    assert_eq!(
        reachable_from_all_ops(&contract),
        (
            vec![
                "acme.orders.v1.Line".to_owned(),
                "acme.orders.v1.Money".to_owned(),
                "acme.orders.v1.Order".to_owned(),
                "acme.orders.v1.Order.Note".to_owned(),
            ],
            vec![
                "acme.orders.v1.Priority".to_owned(),
                "acme.orders.v1.State".to_owned()
            ]
        )
    );
}

#[test]
fn map_entry_messages_are_not_reported_as_reachable_messages() {
    let contract = contract(
        r"
message Order { map<string, string> tags = 1; }
service Orders { rpc Create(Order) returns (Order); }
",
    );

    assert_eq!(
        reachable_from_all_ops(&contract),
        (vec!["acme.orders.v1.Order".to_owned()], Vec::new())
    );
}

#[test]
fn types_of_dependency_packages_are_reachable() {
    let pool = pool_of(&[
        (
            "acme/common/v1/money.proto",
            "syntax = \"proto3\";\npackage acme.common.v1;\nmessage Money { int64 units = 1; }\n",
        ),
        (
            ORDERS_FILE,
            &orders_source(
                r#"
import "acme/common/v1/money.proto";
message Order { acme.common.v1.Money total = 1; }
service Orders { rpc Create(Order) returns (Order); }
"#,
            ),
        ),
    ]);
    let contract = ContractDescriptors::read(pool, &package(), &cluster_policy()).unwrap();

    assert_eq!(
        reachable_from_all_ops(&contract),
        (
            vec![
                "acme.common.v1.Money".to_owned(),
                "acme.orders.v1.Order".to_owned()
            ],
            Vec::new()
        )
    );
}

#[test]
fn declared_errors_are_reachable_by_full_or_package_relative_name() {
    let contract = contract(
        r#"
message M {}
message OrderAlreadyExists { Reason reason = 1; }
message InsufficientStock {}
message Unknown {}
enum Reason { REASON_UNSPECIFIED = 0; }
service Orders {
  rpc Create(M) returns (M) {
    option (ostrel.op) = {
      errors: ["OrderAlreadyExists", ".acme.orders.v1.InsufficientStock", "NoSuchType"]
    };
  }
}
"#,
    );

    assert_eq!(
        reachable_from_all_ops(&contract),
        (
            vec![
                "acme.orders.v1.InsufficientStock".to_owned(),
                "acme.orders.v1.M".to_owned(),
                "acme.orders.v1.OrderAlreadyExists".to_owned(),
            ],
            vec!["acme.orders.v1.Reason".to_owned()]
        )
    );
}

#[test]
fn a_declared_error_name_matching_both_a_full_and_a_package_relative_type_reaches_both() {
    let pool = pool_of(&[
        (
            "conflict/v1/conflict.proto",
            "syntax = \"proto3\";\npackage conflict.v1;\nmessage Error {}\n",
        ),
        (
            ORDERS_FILE,
            &orders_source(
                r#"
import "conflict/v1/conflict.proto";
message M {}
message conflict { message v1 { message Error {} } }
service Orders {
  rpc Create(M) returns (M) { option (ostrel.op) = { errors: ["conflict.v1.Error"] }; }
}
"#,
            ),
        ),
    ]);
    let contract = ContractDescriptors::read(pool, &package(), &cluster_policy()).unwrap();

    assert_eq!(
        reachable_from_all_ops(&contract).0,
        vec![
            "acme.orders.v1.M".to_owned(),
            "acme.orders.v1.conflict.v1.Error".to_owned(),
            "conflict.v1.Error".to_owned(),
        ]
    );
}

#[test]
fn only_the_given_ops_are_roots() {
    let contract = contract(
        r"
message CreateRequest {}
message CancelRequest {}
service Orders {
  rpc Create(CreateRequest) returns (CreateRequest);
  rpc Cancel(CancelRequest) returns (CancelRequest);
}
",
    );

    let reachable = reachable_types(&contract, &[op("acme.orders.v1.Orders/Cancel")]);

    assert_eq!(
        reachable.messages.keys().cloned().collect::<Vec<_>>(),
        vec!["acme.orders.v1.CancelRequest".to_owned()]
    );
}
