use prost_reflect::MethodDescriptor;

use super::*;
use crate::contract_descriptor::test_support::{op, orders_pool};
use crate::op_policy::SourceLayer;

const BODY: &str = r"
message Order {
  message Line { string sku = 1; }
  enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 1; }
  string id = 1;
}
service Orders { rpc Create(Order) returns (Order); }
";

#[test]
fn message_path_is_its_full_name() {
    let pool = orders_pool(BODY);
    let line = pool
        .get_message_by_name("acme.orders.v1.Order.Line")
        .unwrap();

    assert_eq!(
        ElementPath::message(&line).as_str(),
        "acme.orders.v1.Order.Line"
    );
}

#[test]
fn field_path_is_the_message_full_name_and_the_field_name() {
    let pool = orders_pool(BODY);
    let order = pool.get_message_by_name("acme.orders.v1.Order").unwrap();
    let id = order.get_field_by_name("id").unwrap();

    assert_eq!(ElementPath::field(&id).as_str(), "acme.orders.v1.Order.id");
}

#[test]
fn enum_path_is_its_full_name() {
    let pool = orders_pool(BODY);
    let state = pool.get_enum_by_name("acme.orders.v1.Order.State").unwrap();

    assert_eq!(
        ElementPath::enumeration(&state).as_str(),
        "acme.orders.v1.Order.State"
    );
}

#[test]
fn enum_value_path_is_scoped_by_its_enum_not_by_the_enum_parent() {
    let pool = orders_pool(BODY);
    let state = pool.get_enum_by_name("acme.orders.v1.Order.State").unwrap();
    let open = state.get_value_by_name("STATE_OPEN").unwrap();

    assert_eq!(
        ElementPath::enum_value(&open).as_str(),
        "acme.orders.v1.Order.State.STATE_OPEN"
    );
}

#[test]
fn service_path_is_its_full_name() {
    let pool = orders_pool(BODY);
    let orders = pool.get_service_by_name("acme.orders.v1.Orders").unwrap();

    assert_eq!(
        ElementPath::service(&orders).as_str(),
        "acme.orders.v1.Orders"
    );
}

#[test]
fn op_path_is_the_op_id() {
    assert_eq!(
        ElementPath::op(&op("acme.orders.v1.Orders/Create")).as_str(),
        "acme.orders.v1.Orders/Create"
    );
}

#[test]
fn path_displays_as_its_text() {
    assert_eq!(
        ElementPath::op(&op("acme.orders.v1.Orders/Create")).to_string(),
        "acme.orders.v1.Orders/Create"
    );
}

fn create_method() -> MethodDescriptor {
    orders_pool(BODY)
        .get_service_by_name("acme.orders.v1.Orders")
        .unwrap()
        .methods()
        .find(|method| method.name() == "Create")
        .unwrap()
}

#[test]
fn op_layer_option_points_at_the_rpc_option() {
    assert_eq!(
        ElementPath::option(&create_method(), "retry.retry_on", SourceLayer::Op).as_str(),
        "acme.orders.v1.Orders/Create#ostrel.op.retry.retry_on"
    );
}

#[test]
fn service_layer_option_points_at_the_service_defaults() {
    assert_eq!(
        ElementPath::option(&create_method(), "delivery", SourceLayer::Service).as_str(),
        "acme.orders.v1.Orders#ostrel.service_defaults.delivery"
    );
}

#[test]
fn inherited_option_values_point_at_the_rpc_option_that_overrides_them() {
    let method = create_method();
    let paths: Vec<String> = [
        SourceLayer::Builtin,
        SourceLayer::Cluster,
        SourceLayer::GroupOverride,
        SourceLayer::Caller,
    ]
    .into_iter()
    .map(|source| ElementPath::option(&method, "timeout", source).to_string())
    .collect();

    assert_eq!(paths, ["acme.orders.v1.Orders/Create#ostrel.op.timeout"; 4]);
}

#[test]
fn service_option_path_is_the_service_and_its_service_defaults_field() {
    let pool = orders_pool(BODY);
    let service = pool.get_service_by_name("acme.orders.v1.Orders").unwrap();

    assert_eq!(
        ElementPath::service_option(&service, "retry.retry_on").as_str(),
        "acme.orders.v1.Orders#ostrel.service_defaults.retry.retry_on"
    );
}
