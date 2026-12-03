use prost_reflect::{DescriptorPool, FieldDescriptor};

use super::*;
use crate::contract_descriptor::test_support::{ORDERS_FILE, orders_pool, pool_of};

const BODY: &str = r"
enum State { STATE_UNSPECIFIED = 0; }
message Line { string sku = 1; }
message Order {
  double f_double = 1;
  float f_float = 2;
  int32 f_int32 = 3;
  int64 f_int64 = 4;
  uint32 f_uint32 = 5;
  uint64 f_uint64 = 6;
  sint32 f_sint32 = 7;
  sint64 f_sint64 = 8;
  fixed32 f_fixed32 = 9;
  fixed64 f_fixed64 = 10;
  sfixed32 f_sfixed32 = 11;
  sfixed64 f_sfixed64 = 12;
  bool f_bool = 13;
  string f_string = 14;
  bytes f_bytes = 15;
  State state = 16;
  Line line = 17;
  map<string, Line> lines = 18;
  repeated string tags = 19;
  optional string coupon = 20;
  oneof payment { string card = 21; }
}
";

fn field(pool: &DescriptorPool, name: &str) -> FieldDescriptor {
    pool.get_message_by_name("acme.orders.v1.Order")
        .unwrap()
        .get_field_by_name(name)
        .unwrap()
}

#[test]
fn scalar_fields_have_their_scalar_type() {
    let pool = orders_pool(BODY);
    let types: Vec<FieldType> = [
        "f_double",
        "f_float",
        "f_int32",
        "f_int64",
        "f_uint32",
        "f_uint64",
        "f_sint32",
        "f_sint64",
        "f_fixed32",
        "f_fixed64",
        "f_sfixed32",
        "f_sfixed64",
        "f_bool",
        "f_string",
        "f_bytes",
    ]
    .iter()
    .map(|name| FieldType::of(&field(&pool, name)))
    .collect();

    assert_eq!(
        types,
        vec![
            FieldType::Scalar(ScalarType::Double),
            FieldType::Scalar(ScalarType::Float),
            FieldType::Scalar(ScalarType::Int32),
            FieldType::Scalar(ScalarType::Int64),
            FieldType::Scalar(ScalarType::Uint32),
            FieldType::Scalar(ScalarType::Uint64),
            FieldType::Scalar(ScalarType::Sint32),
            FieldType::Scalar(ScalarType::Sint64),
            FieldType::Scalar(ScalarType::Fixed32),
            FieldType::Scalar(ScalarType::Fixed64),
            FieldType::Scalar(ScalarType::Sfixed32),
            FieldType::Scalar(ScalarType::Sfixed64),
            FieldType::Scalar(ScalarType::Bool),
            FieldType::Scalar(ScalarType::String),
            FieldType::Scalar(ScalarType::Bytes),
        ]
    );
}

#[test]
fn scalar_types_display_as_their_proto_keyword() {
    let keywords: Vec<String> = [
        ScalarType::Double,
        ScalarType::Float,
        ScalarType::Int32,
        ScalarType::Int64,
        ScalarType::Uint32,
        ScalarType::Uint64,
        ScalarType::Sint32,
        ScalarType::Sint64,
        ScalarType::Fixed32,
        ScalarType::Fixed64,
        ScalarType::Sfixed32,
        ScalarType::Sfixed64,
        ScalarType::Bool,
        ScalarType::String,
        ScalarType::Bytes,
    ]
    .iter()
    .map(ToString::to_string)
    .collect();

    assert_eq!(
        keywords,
        vec![
            "double", "float", "int32", "int64", "uint32", "uint64", "sint32", "sint64", "fixed32",
            "fixed64", "sfixed32", "sfixed64", "bool", "string", "bytes",
        ]
    );
}

#[test]
fn message_and_enum_fields_have_the_full_name_of_their_type() {
    let pool = orders_pool(BODY);

    assert_eq!(
        (
            FieldType::of(&field(&pool, "line")),
            FieldType::of(&field(&pool, "state")),
        ),
        (
            FieldType::Message("acme.orders.v1.Line".to_owned()),
            FieldType::Enum("acme.orders.v1.State".to_owned()),
        )
    );
}

#[test]
fn map_field_has_its_key_and_value_types() {
    let pool = orders_pool(BODY);

    assert_eq!(
        FieldType::of(&field(&pool, "lines")),
        FieldType::Map {
            key: Box::new(FieldType::Scalar(ScalarType::String)),
            value: Box::new(FieldType::Message("acme.orders.v1.Line".to_owned())),
        }
    );
}

#[test]
fn field_types_display_as_in_proto_source() {
    let map = FieldType::Map {
        key: Box::new(FieldType::Scalar(ScalarType::String)),
        value: Box::new(FieldType::Enum("acme.orders.v1.State".to_owned())),
    };

    assert_eq!(
        (
            FieldType::Scalar(ScalarType::Int32).to_string(),
            FieldType::Message("acme.orders.v1.Line".to_owned()).to_string(),
            map.to_string(),
        ),
        (
            "int32".to_owned(),
            "acme.orders.v1.Line".to_owned(),
            "map<string, acme.orders.v1.State>".to_owned(),
        )
    );
}

#[test]
fn proto3_scalar_without_optional_is_singular() {
    let pool = orders_pool(BODY);

    assert_eq!(
        FieldCardinality::of(&field(&pool, "f_string")),
        FieldCardinality::Singular
    );
}

#[test]
fn proto3_optional_scalar_has_explicit_presence() {
    let pool = orders_pool(BODY);

    assert_eq!(
        FieldCardinality::of(&field(&pool, "coupon")),
        FieldCardinality::Optional
    );
}

#[test]
fn singular_message_field_has_explicit_presence() {
    let pool = orders_pool(BODY);

    assert_eq!(
        FieldCardinality::of(&field(&pool, "line")),
        FieldCardinality::Optional
    );
}

#[test]
fn oneof_member_has_explicit_presence() {
    let pool = orders_pool(BODY);

    assert_eq!(
        FieldCardinality::of(&field(&pool, "card")),
        FieldCardinality::Optional
    );
}

#[test]
fn repeated_field_is_repeated_and_map_field_is_a_map() {
    let pool = orders_pool(BODY);

    assert_eq!(
        (
            FieldCardinality::of(&field(&pool, "tags")),
            FieldCardinality::of(&field(&pool, "lines")),
        ),
        (FieldCardinality::Repeated, FieldCardinality::Map)
    );
}

#[test]
fn proto2_optional_scalar_has_explicit_presence() {
    let pool = pool_of(&[(
        ORDERS_FILE,
        r#"
syntax = "proto2";
package acme.orders.v1;
message Order { optional string id = 1; }
"#,
    )]);

    assert_eq!(
        FieldCardinality::of(&field(&pool, "id")),
        FieldCardinality::Optional
    );
}

#[test]
fn proto2_required_field_is_required() {
    let pool = pool_of(&[(
        ORDERS_FILE,
        r#"
syntax = "proto2";
package acme.orders.v1;
message Order { required string id = 1; }
"#,
    )]);

    assert_eq!(
        FieldCardinality::of(&field(&pool, "id")),
        FieldCardinality::Required
    );
}

#[test]
fn cardinalities_display_as_words() {
    let words: Vec<String> = [
        FieldCardinality::Singular,
        FieldCardinality::Optional,
        FieldCardinality::Required,
        FieldCardinality::Repeated,
        FieldCardinality::Map,
    ]
    .iter()
    .map(ToString::to_string)
    .collect();

    assert_eq!(
        words,
        vec!["singular", "optional", "required", "repeated", "map"]
    );
}

#[test]
fn oneof_membership_names_a_real_oneof_only() {
    let pool = orders_pool(BODY);

    assert_eq!(
        (
            OneofMembership::of(&field(&pool, "card")),
            OneofMembership::of(&field(&pool, "coupon")),
            OneofMembership::of(&field(&pool, "f_string")),
        ),
        (
            OneofMembership::Member("payment".to_owned()),
            OneofMembership::Outside,
            OneofMembership::Outside,
        )
    );
}

#[test]
fn oneof_membership_displays_the_oneof_or_its_absence() {
    assert_eq!(
        (
            OneofMembership::Member("payment".to_owned()).to_string(),
            OneofMembership::Outside.to_string(),
        ),
        ("oneof `payment`".to_owned(), "no oneof".to_owned())
    );
}
