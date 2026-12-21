use super::*;

#[test]
fn a_message_module_is_the_path_of_its_file_with_pb2_as_the_official_generator_names_it() {
    for (prefix, file, module) in [
        (
            "",
            "acme/orders/v1/orders.proto",
            "acme.orders.v1.orders_pb2",
        ),
        (
            "",
            "acme/orders/v1/types/item.proto",
            "acme.orders.v1.types.item_pb2",
        ),
        ("", "orders.proto", "orders_pb2"),
        ("", "api/order-items.proto", "api.order_items_pb2"),
        (
            "gen",
            "acme/orders/v1/orders.proto",
            "gen.acme.orders.v1.orders_pb2",
        ),
        ("gen.acme", "orders.proto", "gen.acme.orders_pb2"),
    ] {
        assert_eq!(message_module(prefix, file), module, "{prefix} {file}");
    }
}

#[test]
fn a_message_module_is_imported_from_the_package_of_its_directory_by_its_own_name() {
    assert_eq!(
        message_import("", "acme/orders/v1/orders.proto"),
        ("acme.orders.v1".to_owned(), "orders_pb2".to_owned())
    );
    assert_eq!(
        message_import("gen", "orders.proto"),
        ("gen".to_owned(), "orders_pb2".to_owned())
    );
    assert_eq!(
        message_import("", "orders.proto"),
        (String::new(), "orders_pb2".to_owned())
    );
}

#[test]
fn the_stub_is_written_beside_the_first_file_named_for_it_under_the_prefix() {
    for (prefix, file, path) in [
        (
            "",
            "acme/orders/v1/orders.proto",
            "acme/orders/v1/orders_ostrel.py",
        ),
        ("", "orders.proto", "orders_ostrel.py"),
        (
            "gen",
            "acme/orders/v1/orders.proto",
            "gen/acme/orders/v1/orders_ostrel.py",
        ),
        (
            "gen.acme",
            "order-items.proto",
            "gen/acme/order_items_ostrel.py",
        ),
    ] {
        assert_eq!(stub_path(prefix, file), path, "{prefix} {file}");
    }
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
