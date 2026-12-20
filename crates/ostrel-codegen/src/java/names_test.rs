use super::*;
use crate::contract::{Contract, FieldPlace, SourceFile};
use crate::test_support::{ORDERS_FILE, ORDERS_HEADER, request_of};

fn contract_of(file: &str, source: &str) -> Contract {
    let request = request_of(&[(file, &format!("{ORDERS_HEADER}{source}"))], "lang=java");
    Contract::of_request(&request).expect("the test contract reads")
}

const SERVICE: &str = "message M {}\nservice Quotes { rpc Create(M) returns (M); }";

fn source_of(file: &str, source: &str) -> SourceFile {
    contract_of(file, source).sources()[0].clone()
}

#[test]
fn the_outer_class_is_the_camel_cased_file_name() {
    for (file, class) in [
        ("acme/orders/v1/orders.proto", "Orders"),
        ("acme/orders/v1/order_items.proto", "OrderItems"),
        ("acme/orders/v1/v2_api.proto", "V2Api"),
        ("acme/orders/v1/a1b.proto", "A1B"),
        ("acme/orders/v1/AlreadyCamel.proto", "AlreadyCamel"),
        ("orders.proto", "Orders"),
        ("acme/orders/v1/order-items.proto", "OrderItems"),
    ] {
        assert_eq!(outer_class_name(&source_of(file, SERVICE)), class, "{file}");
    }
}

#[test]
fn an_outer_class_that_a_top_level_type_of_the_file_is_named_like_gets_outer_class_appended() {
    for body in [
        "message Orders {}\nmessage M {}\nservice Quotes { rpc Create(M) returns (M); }",
        "enum Orders { ORDERS_UNSPECIFIED = 0; }\nmessage M {}\nservice Quotes { rpc Create(M) returns (M); }",
        "message M {}\nservice Orders { rpc Create(M) returns (M); }",
    ] {
        assert_eq!(
            outer_class_name(&source_of(ORDERS_FILE, body)),
            "OrdersOuterClass",
            "{body}"
        );
    }
}

/// `protoc` compares the outer class name with the simple name of every message and enum of the file at any
/// depth, so a type nested in another renames it too (protoc 28.3 writes `OrdersOuterClass.java` for each of
/// these, which was run to establish it).
#[test]
fn an_outer_class_a_nested_type_of_the_file_is_named_like_gets_outer_class_appended() {
    for body in [
        "message Quote { message Orders {} }\nmessage M {}\nservice Quotes { rpc Create(M) returns (M); }",
        "message Quote { enum Orders { ORDERS_UNSPECIFIED = 0; } }\nmessage M {}\nservice Quotes { rpc Create(M) returns (M); }",
        "message A { message B { message Orders {} } }\nmessage M {}\nservice Quotes { rpc Create(M) returns (M); }",
    ] {
        assert_eq!(
            outer_class_name(&source_of(ORDERS_FILE, body)),
            "OrdersOuterClass",
            "{body}"
        );
    }
}

/// What `protoc` does not compare: a field, a oneof or an enum value of the file's name leaves the outer
/// class alone (protoc 28.3 writes `Fieldname.java`, `Oneofname.java` and `Evalue.java` for these shapes).
#[test]
fn a_field_a_oneof_or_an_enum_value_named_like_the_file_leaves_the_outer_class_alone() {
    for body in [
        "message M { string orders = 1; }\nservice Quotes { rpc Create(M) returns (M); }",
        "message M { oneof orders { string a = 1; } }\nservice Quotes { rpc Create(M) returns (M); }",
        "enum Kind { ORDERS = 0; }\nmessage M {}\nservice Quotes { rpc Create(M) returns (M); }",
    ] {
        assert_eq!(
            outer_class_name(&source_of(ORDERS_FILE, body)),
            "Orders",
            "{body}"
        );
    }
}

#[test]
fn an_outer_class_the_file_names_is_used_as_it_is_whatever_the_file_declares() {
    let source = source_of(
        ORDERS_FILE,
        "option java_outer_classname = \"Orders\";\nmessage Orders {}\nmessage M {}\nservice Quotes { rpc Create(M) returns (M); }",
    );

    assert_eq!(outer_class_name(&source), "Orders");
}

#[test]
fn a_message_is_named_through_the_package_of_the_file_and_its_outer_class() {
    let contract = contract_of(ORDERS_FILE, SERVICE);
    let request = contract.services()[0].ops()[0].request_type();

    assert_eq!(message_class(&contract, request), "acme.orders.v1.Orders.M");
}

#[test]
fn the_java_package_option_replaces_the_protobuf_package() {
    let contract = contract_of(
        ORDERS_FILE,
        &format!("option java_package = \"io.acme.orders\";\n{SERVICE}"),
    );
    let request = contract.services()[0].ops()[0].request_type();

    assert_eq!(message_class(&contract, request), "io.acme.orders.Orders.M");
}

#[test]
fn with_multiple_files_a_message_is_a_top_level_class_of_the_package() {
    let contract = contract_of(
        ORDERS_FILE,
        &format!("option java_multiple_files = true;\n{SERVICE}"),
    );
    let request = contract.services()[0].ops()[0].request_type();

    assert_eq!(message_class(&contract, request), "acme.orders.v1.M");
}

#[test]
fn a_nested_message_is_named_through_every_message_it_is_nested_in() {
    let contract = contract_of(
        ORDERS_FILE,
        "message Quote { message Line {} }\nservice Quotes { rpc Price(Quote.Line) returns (Quote); }",
    );
    let op = &contract.services()[0].ops()[0];

    assert_eq!(
        message_class(&contract, op.request_type()),
        "acme.orders.v1.Orders.Quote.Line"
    );
    assert_eq!(
        message_class(&contract, op.response_type()),
        "acme.orders.v1.Orders.Quote"
    );
}

#[test]
fn the_top_level_classes_protoc_writes_are_the_outer_class_and_with_multiple_files_the_messages_and_enums()
 {
    let plain = contract_of(ORDERS_FILE, SERVICE);
    let multiple = contract_of(
        ORDERS_FILE,
        &format!("option java_multiple_files = true;\nenum E {{ E_UNSPECIFIED = 0; }}\n{SERVICE}"),
    );

    assert_eq!(
        top_level_classes(&plain),
        [("acme.orders.v1".to_owned(), "Orders".to_owned())]
    );
    assert_eq!(
        top_level_classes(&multiple),
        [
            ("acme.orders.v1".to_owned(), "Orders".to_owned()),
            ("acme.orders.v1".to_owned(), "M".to_owned()),
            ("acme.orders.v1".to_owned(), "E".to_owned()),
        ]
    );
}

#[test]
fn an_accessor_is_named_as_protoc_java_names_it() {
    for (field, accessor) in [
        ("order_id", "OrderId"),
        ("orderID", "OrderID"),
        ("v2key", "V2Key"),
        ("order_id_2x", "OrderId2X"),
        ("a__b", "AB"),
        ("sku", "Sku"),
        ("class", "Class_"),
        ("cached_size", "CachedSize_"),
        ("serialized_size", "SerializedSize_"),
        ("classes", "Classes"),
        ("class_", "Class_"),
        ("Class", "Class_"),
        ("CLASS", "CLASS"),
        ("unknown_fields", "UnknownFields_"),
        ("all_fields", "AllFields_"),
        ("descriptor_for_type", "DescriptorForType_"),
        ("default_instance_for_type", "DefaultInstanceForType_"),
        ("parser_for_type", "ParserForType_"),
        ("initialization_error_string", "InitializationErrorString_"),
        ("serializedSize", "SerializedSize_"),
        ("_order_id", "OrderId"),
        ("hash_code", "HashCode"),
        ("initialized", "Initialized"),
        ("type", "Type"),
        ("parser", "Parser"),
    ] {
        assert_eq!(
            accessor_name(field, &FieldPlace::beside(1, &[])),
            accessor,
            "{field}"
        );
    }
}

#[test]
fn an_accessor_clashing_with_a_repeated_siblings_has_the_field_number_protoc_java_appends() {
    for (field, siblings, accessor) in [
        ("foo_count", &["foo"][..], "FooCount2"),
        ("foo_list", &["foo"][..], "FooList2"),
        ("foo_Count", &["foo"][..], "FooCount2"),
        ("foo_bar_count", &["fooBar"][..], "FooBarCount2"),
        ("foo_counts", &["foo"][..], "FooCounts"),
        ("foo_map", &["foo"][..], "FooMap"),
        ("bar_count", &["foo"][..], "BarCount"),
        ("foo", &["foo_x"][..], "Foo"),
    ] {
        assert_eq!(
            accessor_name(field, &FieldPlace::beside(2, siblings)),
            accessor,
            "{field}"
        );
    }
}
