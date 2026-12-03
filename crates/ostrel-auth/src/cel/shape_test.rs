use super::super::test_support::{message, order, scalars};
use super::*;

fn scalar_field(name: &str) -> Shape {
    Shape::of_field(&scalars().get_field_by_name(name).unwrap())
}

fn order_field(name: &str) -> Shape {
    Shape::of_field(&order().get_field_by_name(name).unwrap())
}

fn list(element: Shape) -> Shape {
    Shape::List(Box::new(element))
}

fn map(key: Shape, value: Shape) -> Shape {
    Shape::Map(Box::new(key), Box::new(value))
}

#[test]
fn floating_point_fields_are_doubles() {
    assert_eq!(scalar_field("f_double"), Shape::Double);
    assert_eq!(scalar_field("f_float"), Shape::Double);
}

#[test]
fn signed_integer_fields_are_ints() {
    for name in [
        "f_int32",
        "f_int64",
        "f_sint32",
        "f_sint64",
        "f_sfixed32",
        "f_sfixed64",
    ] {
        assert_eq!(scalar_field(name), Shape::Int, "{name}");
    }
}

#[test]
fn enum_fields_are_ints() {
    assert_eq!(scalar_field("f_enum"), Shape::Int);
}

#[test]
fn unsigned_integer_fields_are_uints() {
    for name in ["f_uint32", "f_uint64", "f_fixed32", "f_fixed64"] {
        assert_eq!(scalar_field(name), Shape::Uint, "{name}");
    }
}

#[test]
fn bool_string_and_bytes_fields_keep_their_kind() {
    assert_eq!(scalar_field("f_bool"), Shape::Bool);
    assert_eq!(scalar_field("f_string"), Shape::String);
    assert_eq!(scalar_field("f_bytes"), Shape::Bytes);
}

#[test]
fn timestamp_and_duration_fields_are_cel_timestamps_and_durations() {
    assert_eq!(order_field("placed_at"), Shape::Timestamp);
    assert_eq!(order_field("hold_for"), Shape::Duration);
}

#[test]
fn other_message_fields_are_messages() {
    assert_eq!(
        order_field("address"),
        Shape::Message(message("ostrel.test.v1.Address"))
    );
}

#[test]
fn wrapper_fields_are_plain_messages() {
    assert_eq!(
        order_field("note"),
        Shape::Message(message("google.protobuf.StringValue"))
    );
}

#[test]
fn repeated_fields_are_lists_of_their_element() {
    assert_eq!(order_field("labels"), list(Shape::String));
    assert_eq!(
        order_field("items"),
        list(Shape::Message(message("ostrel.test.v1.Item")))
    );
}

#[test]
fn map_fields_are_maps_of_their_key_and_value() {
    assert_eq!(order_field("tags"), map(Shape::String, Shape::String));
    assert_eq!(
        order_field("by_position"),
        map(Shape::Int, Shape::Message(message("ostrel.test.v1.Item")))
    );
    assert_eq!(order_field("by_flag"), map(Shape::Bool, Shape::String));
    assert_eq!(order_field("by_uint64"), map(Shape::Uint, Shape::String));
}

#[test]
fn string_map_has_string_keys() {
    assert_eq!(
        Shape::string_map(Shape::Dyn),
        map(Shape::String, Shape::Dyn)
    );
}

#[test]
fn shapes_are_named_by_their_cel_type() {
    let names = [
        (Shape::Dyn, "dyn"),
        (Shape::Bool, "bool"),
        (Shape::Int, "int"),
        (Shape::Uint, "uint"),
        (Shape::Double, "double"),
        (Shape::String, "string"),
        (Shape::Bytes, "bytes"),
        (Shape::Null, "null"),
        (Shape::Timestamp, "timestamp"),
        (Shape::Duration, "duration"),
        (Shape::Type, "type"),
        (list(Shape::Int), "list"),
        (map(Shape::String, Shape::Int), "map"),
        (Shape::Object(ObjectShape::Client), "map"),
    ];
    for (shape, name) in names {
        assert_eq!(shape.name(), name, "{shape:?}");
    }
}

#[test]
fn messages_are_named_by_their_full_name() {
    assert_eq!(Shape::Message(order()).name(), "ostrel.test.v1.Order");
}

#[test]
fn dyn_may_be_any_result_type() {
    for result_type in [ResultType::Bool, ResultType::String, ResultType::Attribute] {
        assert!(Shape::Dyn.may_be(result_type), "{result_type}");
    }
}

#[test]
fn only_bools_may_be_bool_results() {
    assert!(Shape::Bool.may_be(ResultType::Bool));
    for shape in [Shape::String, Shape::Int, list(Shape::Bool), Shape::Null] {
        assert!(!shape.may_be(ResultType::Bool), "{shape:?}");
    }
}

#[test]
fn only_strings_may_be_string_results() {
    assert!(Shape::String.may_be(ResultType::String));
    for shape in [Shape::Bool, Shape::Bytes, Shape::Int, list(Shape::String)] {
        assert!(!shape.may_be(ResultType::String), "{shape:?}");
    }
}

#[test]
fn strings_bools_ints_and_string_lists_may_be_attribute_values() {
    for shape in [
        Shape::String,
        Shape::Bool,
        Shape::Int,
        list(Shape::String),
        list(Shape::Dyn),
    ] {
        assert!(shape.may_be(ResultType::Attribute), "{shape:?}");
    }
}

#[test]
fn other_shapes_may_not_be_attribute_values() {
    for shape in [
        Shape::Uint,
        Shape::Double,
        Shape::Bytes,
        Shape::Null,
        Shape::Timestamp,
        Shape::Duration,
        Shape::Type,
        list(Shape::Int),
        list(list(Shape::String)),
        map(Shape::String, Shape::String),
        Shape::Object(ObjectShape::Client),
        Shape::Message(order()),
    ] {
        assert!(!shape.may_be(ResultType::Attribute), "{shape:?}");
    }
}

#[test]
fn common_of_no_shapes_is_dyn() {
    assert_eq!(Shape::common([]), Shape::Dyn);
}

#[test]
fn common_of_equal_shapes_is_that_shape() {
    assert_eq!(Shape::common([Shape::Int]), Shape::Int);
    assert_eq!(
        Shape::common([list(Shape::String), list(Shape::String)]),
        list(Shape::String)
    );
}

#[test]
fn common_of_differing_shapes_is_dyn() {
    assert_eq!(Shape::common([Shape::Int, Shape::Uint]), Shape::Dyn);
    assert_eq!(
        Shape::common([Shape::Int, Shape::Int, Shape::Double]),
        Shape::Dyn
    );
}

#[test]
fn client_has_a_string_id_and_string_labels() {
    assert_eq!(ObjectShape::Client.field("id"), Some(Shape::String));
    assert_eq!(
        ObjectShape::Client.field("labels"),
        Some(map(Shape::String, Shape::String))
    );
    assert_eq!(ObjectShape::Client.field("tenant"), None);
}

#[test]
fn op_has_string_id_package_service_and_method() {
    for name in ["id", "package", "service", "method"] {
        assert_eq!(ObjectShape::Op.field(name), Some(Shape::String), "{name}");
    }
    assert_eq!(ObjectShape::Op.field("labels"), None);
}

#[test]
fn call_has_its_string_fields() {
    for name in [
        "id",
        "op",
        "tenant",
        "scope",
        "client_id",
        "user_issuer",
        "user_subject",
    ] {
        assert_eq!(ObjectShape::Call.field(name), Some(Shape::String), "{name}");
    }
    assert_eq!(ObjectShape::Call.field("client"), None);
}

#[test]
fn caller_has_client_user_tenant_and_scope() {
    assert_eq!(
        ObjectShape::Caller.field("client"),
        Some(Shape::Object(ObjectShape::Client))
    );
    assert_eq!(
        ObjectShape::Caller.field("user"),
        Some(map(Shape::String, Shape::Dyn))
    );
    assert_eq!(ObjectShape::Caller.field("tenant"), Some(Shape::String));
    assert_eq!(ObjectShape::Caller.field("scope"), Some(Shape::String));
    assert_eq!(ObjectShape::Caller.field("id"), None);
}

#[test]
fn identity_fields_are_case_sensitive() {
    assert_eq!(ObjectShape::Client.field("ID"), None);
    assert_eq!(ObjectShape::Op.field(""), None);
}
