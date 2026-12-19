use super::*;

#[test]
fn a_module_is_named_by_the_path_of_its_message_file_without_the_proto_suffix_and_with_pb() {
    assert_eq!(
        message_module("acme/orders/v1/orders.proto"),
        "acme/orders/v1/orders_pb"
    );
    assert_eq!(message_module("orders.proto"), "orders_pb");
}

#[test]
fn the_stub_is_written_beside_the_first_file_and_named_for_it() {
    assert_eq!(
        stub_path("acme/orders/v1/orders.proto"),
        "acme/orders/v1/orders_ostrel.ts"
    );
    assert_eq!(stub_path("orders.proto"), "orders_ostrel.ts");
}

#[test]
fn an_import_is_relative_to_the_directory_of_the_stub() {
    for (from, to, expected) in [
        ("acme/orders/v1", "acme/orders/v1/orders_pb", "./orders_pb"),
        (
            "acme/orders/v1",
            "acme/types/item_pb",
            "../../types/item_pb",
        ),
        ("acme/orders/v1", "acme/orders/v1/sub/x_pb", "./sub/x_pb"),
        ("acme/orders/v1", "other/x_pb", "../../../other/x_pb"),
        ("", "orders_pb", "./orders_pb"),
        ("", "acme/x_pb", "./acme/x_pb"),
        ("acme", "x_pb", "../x_pb"),
    ] {
        assert_eq!(relative_import(from, to), expected, "{from} -> {to}");
    }
}

#[test]
fn a_nested_message_is_one_name_joined_by_underscores_as_protobuf_es_writes_it() {
    assert_eq!(
        message_type(&["Quote".to_owned(), "Line".to_owned()]),
        "Quote_Line"
    );
    assert_eq!(message_type(&["Quote".to_owned()]), "Quote");
}

#[test]
fn a_field_is_named_in_lower_camel_case_as_protobuf_es_names_it() {
    assert_eq!(field_name("order_id"), "orderId");
    assert_eq!(field_name("sku"), "sku");
    assert_eq!(field_name("entry"), "entry");
}

#[test]
fn a_field_is_named_as_protobuf_es_names_its_property() {
    for (field, property) in [
        ("orderID", "orderID"),
        ("v2key", "v2key"),
        ("foo_2bar", "foo2bar"),
        ("foo__bar", "fooBar"),
        ("order_id", "orderId"),
        ("constructor", "constructor$"),
        ("toString", "toString$"),
        ("toJSON", "toJSON$"),
        ("valueOf", "valueOf$"),
        ("to_json", "toJson"),
        ("class", "class"),
    ] {
        assert_eq!(field_name(field), property, "{field}");
    }
}
