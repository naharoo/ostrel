use super::*;

#[test]
fn a_message_module_is_the_stem_of_its_file_with_pb2_under_the_package() {
    assert_eq!(
        message_module("acme.orders.v1", "acme/orders/v1/orders.proto"),
        "acme.orders.v1.orders_pb2"
    );
    assert_eq!(message_module("gen", "orders.proto"), "gen.orders_pb2");
}

#[test]
fn a_message_module_is_imported_from_its_package_by_its_own_name() {
    assert_eq!(
        message_import("acme.orders.v1", "acme/orders/v1/orders.proto"),
        ("acme.orders.v1".to_owned(), "orders_pb2".to_owned())
    );
}

#[test]
fn the_stub_is_written_in_the_package_of_the_messages_named_for_the_first_file() {
    assert_eq!(
        stub_path("acme.orders.v1", "acme/orders/v1/orders.proto"),
        "acme/orders/v1/orders_ostrel.py"
    );
    assert_eq!(stub_path("gen", "orders.proto"), "gen/orders_ostrel.py");
}

#[test]
fn a_nested_message_is_reached_through_the_messages_it_is_nested_in() {
    assert_eq!(
        message_type(&["Quote".to_owned(), "Line".to_owned()]),
        "Quote.Line"
    );
    assert_eq!(message_type(&["Quote".to_owned()]), "Quote");
}

#[test]
fn a_field_is_read_by_its_proto_name_or_through_getattr_where_the_name_is_a_keyword() {
    assert_eq!(field_access("request", "order_id"), "request.order_id");
    assert_eq!(
        field_access("request", "from"),
        "getattr(request, \"from\")"
    );
    assert_eq!(
        field_access("request.line", "class"),
        "getattr(request.line, \"class\")"
    );
}
