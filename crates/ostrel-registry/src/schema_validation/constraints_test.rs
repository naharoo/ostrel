use prost_reflect::{DynamicMessage, MapKey, Value};

use crate::schema_validation::test_support::{instance, schema};
use crate::schema_validation::{PayloadError, PayloadSchema};

/// Each violation as field, rule and message; empty when `message` is valid.
fn violations(schema: &PayloadSchema, message: &DynamicMessage) -> Vec<(String, String, String)> {
    match schema.check(message) {
        Ok(()) => Vec::new(),
        Err(PayloadError::Constraints(violations)) => violations
            .as_slice()
            .iter()
            .map(|violation| {
                (
                    violation.field.clone(),
                    violation.rule.clone(),
                    violation.message.clone(),
                )
            })
            .collect(),
        Err(other) => panic!("expected constraint violations, got {other:?}"),
    }
}

/// The violations of a `Subject` message of `body` with `fields` set.
fn check(body: &str, fields: &[(&str, Value)]) -> Vec<(String, String, String)> {
    let schema = schema(body, "Subject");
    violations(&schema, &instance(&schema, fields))
}

fn violation(field: &str, rule: &str, message: &str) -> Vec<(String, String, String)> {
    vec![(field.to_owned(), rule.to_owned(), message.to_owned())]
}

fn text(value: &str) -> Value {
    Value::String(value.to_owned())
}

const REQUIRED: &str = r"
message Item { string sku = 1; }
message Subject {
  string id = 1 [(buf.validate.field).required = true];
  Item item = 2 [(buf.validate.field).required = true];
  repeated string tags = 3 [(buf.validate.field).required = true];
  oneof choice { string choice_id = 4 [(buf.validate.field).required = true]; }
  optional int32 count = 5 [(buf.validate.field).required = true];
}
";

#[test]
fn required_fields_that_are_unset_or_empty_are_violations() {
    assert_eq!(
        check(REQUIRED, &[]),
        ["id", "item", "tags", "choice_id", "count"].map(|field| (
            field.to_owned(),
            "required".to_owned(),
            "value is required".to_owned()
        ))
    );
}

#[test]
fn required_fields_that_are_set_are_accepted() {
    let item = DynamicMessage::new(
        schema(REQUIRED, "Subject")
            .message()
            .get_field_by_name("item")
            .unwrap()
            .kind()
            .as_message()
            .unwrap()
            .clone(),
    );

    assert_eq!(
        check(
            REQUIRED,
            &[
                ("id", text("o-1")),
                ("item", Value::Message(item)),
                ("tags", Value::List(vec![text("a")])),
                ("choice_id", text("c")),
                ("count", Value::I32(0)),
            ]
        ),
        []
    );
}

const STRING_LENGTHS: &str = r"
message Subject {
  string id = 1 [(buf.validate.field).string = { min_len: 3, max_len: 5 }];
}
";

#[test]
fn string_lengths_at_their_bounds_are_accepted() {
    assert_eq!(
        (
            check(STRING_LENGTHS, &[("id", text("abc"))]),
            check(STRING_LENGTHS, &[("id", text("abcde"))])
        ),
        (vec![], vec![])
    );
}

#[test]
fn a_string_shorter_than_min_len_is_a_violation() {
    assert_eq!(
        check(STRING_LENGTHS, &[("id", text("ab"))]),
        violation(
            "id",
            "string.min_len",
            "value length must be at least 3 characters"
        )
    );
}

#[test]
fn a_string_longer_than_max_len_is_a_violation() {
    assert_eq!(
        check(STRING_LENGTHS, &[("id", text("abcdef"))]),
        violation(
            "id",
            "string.max_len",
            "value length must be at most 5 characters"
        )
    );
}

#[test]
fn string_lengths_count_characters_not_bytes() {
    assert_eq!(
        check(STRING_LENGTHS, &[("id", text("äöü"))]),
        Vec::<(String, String, String)>::new()
    );
}

#[test]
fn rules_apply_to_the_default_value_of_a_field_without_presence() {
    assert_eq!(
        check(STRING_LENGTHS, &[]),
        violation(
            "id",
            "string.min_len",
            "value length must be at least 3 characters"
        )
    );
}

#[test]
fn rules_skip_an_unset_field_with_explicit_presence() {
    assert_eq!(
        check(
            "message Subject { optional string id = 1 [(buf.validate.field).string.min_len = 3]; }",
            &[]
        ),
        []
    );
}

const PATTERN: &str = r#"
message Subject {
  string id = 1 [(buf.validate.field).string.pattern = "^[a-z]+$"];
  string code = 2 [(buf.validate.field).string.pattern = "b"];
}
"#;

#[test]
fn a_string_matching_its_pattern_is_accepted_and_patterns_are_unanchored() {
    assert_eq!(
        check(PATTERN, &[("id", text("abc")), ("code", text("abc"))]),
        []
    );
}

#[test]
fn a_string_not_matching_its_pattern_is_a_violation() {
    assert_eq!(
        check(PATTERN, &[("id", text("ab1")), ("code", text("b"))]),
        violation(
            "id",
            "string.pattern",
            "value does not match regex pattern `^[a-z]+$`"
        )
    );
}

const STRING_SETS: &str = r#"
message Subject {
  string color = 1 [(buf.validate.field).string = { in: ["red", "green"] }];
  string name = 2 [(buf.validate.field).string = { not_in: ["admin", "root"] }];
}
"#;

#[test]
fn strings_inside_in_and_outside_not_in_are_accepted() {
    assert_eq!(
        check(
            STRING_SETS,
            &[("color", text("green")), ("name", text("alice"))]
        ),
        []
    );
}

#[test]
fn strings_outside_in_or_inside_not_in_are_violations() {
    assert_eq!(
        check(
            STRING_SETS,
            &[("color", text("blue")), ("name", text("root"))]
        ),
        [
            (
                "color".to_owned(),
                "string.in".to_owned(),
                "value must be in list [red, green]".to_owned()
            ),
            (
                "name".to_owned(),
                "string.not_in".to_owned(),
                "value must not be in list [admin, root]".to_owned()
            ),
        ]
    );
}

const BYTES_LENGTHS: &str = r"
message Subject {
  bytes token = 1 [(buf.validate.field).bytes = { min_len: 2, max_len: 3 }];
}
";

#[test]
fn bytes_lengths_count_bytes_at_their_bounds() {
    assert_eq!(
        (
            check(BYTES_LENGTHS, &[("token", Value::Bytes(vec![1, 2].into()))]),
            check(
                BYTES_LENGTHS,
                &[("token", Value::Bytes(vec![1, 2, 3].into()))]
            ),
            check(BYTES_LENGTHS, &[("token", Value::Bytes(vec![1].into()))]),
            check(
                BYTES_LENGTHS,
                &[("token", Value::Bytes(vec![1, 2, 3, 4].into()))]
            ),
        ),
        (
            vec![],
            vec![],
            violation(
                "token",
                "bytes.min_len",
                "value length must be at least 2 bytes"
            ),
            violation(
                "token",
                "bytes.max_len",
                "value length must be at most 3 bytes"
            ),
        )
    );
}

const INT_BOUNDS: &str = r"
message Subject {
  int32 exclusive = 1 [(buf.validate.field).int32 = { gt: 0, lt: 10 }];
  int32 inclusive = 2 [(buf.validate.field).int32 = { gte: 0, lte: 10 }];
  int32 exact = 3 [(buf.validate.field).int32.const = 7];
}
";

fn int_bounds(exclusive: i32, inclusive: i32, exact: i32) -> Vec<(String, String, String)> {
    check(
        INT_BOUNDS,
        &[
            ("exclusive", Value::I32(exclusive)),
            ("inclusive", Value::I32(inclusive)),
            ("exact", Value::I32(exact)),
        ],
    )
}

#[test]
fn integers_inside_their_bounds_are_accepted() {
    assert_eq!(
        (int_bounds(1, 0, 7), int_bounds(9, 10, 7)),
        (vec![], vec![])
    );
}

#[test]
fn integers_on_or_outside_exclusive_bounds_are_violations() {
    assert_eq!(
        (int_bounds(0, 5, 7), int_bounds(10, 5, 7)),
        (
            violation("exclusive", "int32.gt", "value must be greater than 0"),
            violation("exclusive", "int32.lt", "value must be less than 10"),
        )
    );
}

#[test]
fn integers_outside_inclusive_bounds_are_violations() {
    assert_eq!(
        (int_bounds(5, -1, 7), int_bounds(5, 11, 7)),
        (
            violation(
                "inclusive",
                "int32.gte",
                "value must be greater than or equal to 0"
            ),
            violation(
                "inclusive",
                "int32.lte",
                "value must be less than or equal to 10"
            ),
        )
    );
}

#[test]
fn an_integer_other_than_its_const_is_a_violation() {
    assert_eq!(
        int_bounds(5, 5, 8),
        violation("exact", "int32.const", "value must equal 7")
    );
}

#[test]
fn every_integer_type_is_compared_by_value() {
    let body = r"
message Subject {
  int64 a = 1 [(buf.validate.field).int64.gt = -5];
  uint32 b = 2 [(buf.validate.field).uint32.lte = 4];
  uint64 c = 3 [(buf.validate.field).uint64.gte = 18446744073709551615];
  sint32 d = 4 [(buf.validate.field).sint32.lt = -1];
  sint64 e = 5 [(buf.validate.field).sint64.const = -9];
  fixed32 f = 6 [(buf.validate.field).fixed32.gt = 1];
  fixed64 g = 7 [(buf.validate.field).fixed64.lt = 3];
  sfixed32 h = 8 [(buf.validate.field).sfixed32.gte = -2];
  sfixed64 i = 9 [(buf.validate.field).sfixed64.lte = -2];
}
";

    assert_eq!(
        (
            check(
                body,
                &[
                    ("a", Value::I64(-4)),
                    ("b", Value::U32(4)),
                    ("c", Value::U64(u64::MAX)),
                    ("d", Value::I32(-2)),
                    ("e", Value::I64(-9)),
                    ("f", Value::U32(2)),
                    ("g", Value::U64(2)),
                    ("h", Value::I32(-2)),
                    ("i", Value::I64(-2)),
                ]
            ),
            check(
                body,
                &[
                    ("a", Value::I64(-5)),
                    ("b", Value::U32(5)),
                    ("c", Value::U64(u64::MAX - 1)),
                    ("d", Value::I32(-1)),
                    ("e", Value::I64(9)),
                    ("f", Value::U32(1)),
                    ("g", Value::U64(3)),
                    ("h", Value::I32(-3)),
                    ("i", Value::I64(-1)),
                ]
            )
            .into_iter()
            .map(|(field, rule, _)| (field, rule))
            .collect::<Vec<_>>(),
        ),
        (
            vec![],
            [
                ("a", "int64.gt"),
                ("b", "uint32.lte"),
                ("c", "uint64.gte"),
                ("d", "sint32.lt"),
                ("e", "sint64.const"),
                ("f", "fixed32.gt"),
                ("g", "fixed64.lt"),
                ("h", "sfixed32.gte"),
                ("i", "sfixed64.lte"),
            ]
            .map(|(field, rule)| (field.to_owned(), rule.to_owned()))
            .to_vec()
        )
    );
}

const FLOAT_BOUNDS: &str = r"
message Subject {
  double amount = 1 [(buf.validate.field).double = { gt: 0, lte: 100 }];
  float ratio = 2 [(buf.validate.field).float = { gte: 0.5, lt: 1 }];
  double exact = 3 [(buf.validate.field).double.const = 2.5];
}
";

#[test]
fn floats_are_compared_against_their_bounds() {
    assert_eq!(
        (
            check(
                FLOAT_BOUNDS,
                &[
                    ("amount", Value::F64(100.0)),
                    ("ratio", Value::F32(0.5)),
                    ("exact", Value::F64(2.5)),
                ]
            ),
            check(
                FLOAT_BOUNDS,
                &[
                    ("amount", Value::F64(0.0)),
                    ("ratio", Value::F32(1.0)),
                    ("exact", Value::F64(2.4)),
                ]
            ),
        ),
        (
            vec![],
            vec![
                (
                    "amount".to_owned(),
                    "double.gt".to_owned(),
                    "value must be greater than 0".to_owned()
                ),
                (
                    "ratio".to_owned(),
                    "float.lt".to_owned(),
                    "value must be less than 1".to_owned()
                ),
                (
                    "exact".to_owned(),
                    "double.const".to_owned(),
                    "value must equal 2.5".to_owned()
                ),
            ]
        )
    );
}

#[test]
fn nan_satisfies_no_bound() {
    assert_eq!(
        check(
            FLOAT_BOUNDS,
            &[
                ("amount", Value::F64(f64::NAN)),
                ("ratio", Value::F32(0.75)),
                ("exact", Value::F64(2.5)),
            ]
        ),
        [
            (
                "amount".to_owned(),
                "double.gt".to_owned(),
                "value must be greater than 0".to_owned()
            ),
            (
                "amount".to_owned(),
                "double.lte".to_owned(),
                "value must be less than or equal to 100".to_owned()
            ),
        ]
    );
}

const ITEMS: &str = r"
message Subject {
  repeated string tags = 1 [(buf.validate.field).repeated = { min_items: 1, max_items: 2 }];
}
";

#[test]
fn repeated_fields_within_their_item_counts_are_accepted() {
    assert_eq!(
        (
            check(ITEMS, &[("tags", Value::List(vec![text("a")]))]),
            check(ITEMS, &[("tags", Value::List(vec![text("a"), text("b")]))]),
        ),
        (vec![], vec![])
    );
}

#[test]
fn repeated_fields_outside_their_item_counts_are_violations() {
    assert_eq!(
        (
            check(ITEMS, &[]),
            check(
                ITEMS,
                &[("tags", Value::List(vec![text("a"), text("b"), text("c")]))]
            ),
        ),
        (
            violation(
                "tags",
                "repeated.min_items",
                "value must contain at least 1 item(s)"
            ),
            violation(
                "tags",
                "repeated.max_items",
                "value must contain at most 2 item(s)"
            ),
        )
    );
}

const DEFINED: &str = r"
enum Color { COLOR_UNSPECIFIED = 0; COLOR_RED = 1; }
message Subject {
  Color color = 1 [(buf.validate.field).enum.defined_only = true];
}
";

#[test]
fn defined_enum_values_are_accepted_and_undefined_ones_are_violations() {
    assert_eq!(
        (
            check(DEFINED, &[("color", Value::EnumNumber(1))]),
            check(DEFINED, &[("color", Value::EnumNumber(7))]),
        ),
        (
            vec![],
            violation(
                "color",
                "enum.defined_only",
                "value must be one of the defined enum values"
            ),
        )
    );
}

const NESTED: &str = r"
message Line { string sku = 1 [(buf.validate.field).string.min_len = 2]; }
message Subject {
  Line first = 1;
  repeated Line lines = 2;
  map<string, Line> by_key = 3;
}
";

#[test]
fn nested_messages_report_violations_at_their_field_paths() {
    let schema = schema(NESTED, "Subject");
    let line_type = schema
        .message()
        .get_field_by_name("first")
        .unwrap()
        .kind()
        .as_message()
        .unwrap()
        .clone();
    let line = |sku: &str| {
        let mut line = DynamicMessage::new(line_type.clone());
        line.set_field_by_name("sku", text(sku));
        Value::Message(line)
    };
    let subject = instance(
        &schema,
        &[
            ("first", line("x")),
            ("lines", Value::List(vec![line("ok"), line("y")])),
            (
                "by_key",
                Value::Map([(MapKey::String("k".to_owned()), line("z"))].into()),
            ),
        ],
    );

    assert_eq!(
        violations(&schema, &subject),
        ["first.sku", "lines[1].sku", "by_key[k].sku"].map(|field| (
            field.to_owned(),
            "string.min_len".to_owned(),
            "value length must be at least 2 characters".to_owned()
        ))
    );
}

#[test]
fn unset_nested_messages_are_not_checked() {
    assert_eq!(check(NESTED, &[]), []);
}

#[test]
fn map_values_are_checked_under_keys_of_every_key_type() {
    let schema = schema(
        r"
message Line { string sku = 1 [(buf.validate.field).string.min_len = 2]; }
message Subject {
  map<bool, Line> flags = 1;
  map<int32, Line> small = 2;
  map<int64, Line> large = 3;
  map<uint32, Line> unsigned = 4;
  map<uint64, Line> huge = 5;
  map<string, string> plain = 6;
}
",
        "Subject",
    );
    let line_type = schema
        .message()
        .parent_pool()
        .get_message_by_name("acme.orders.v1.Line")
        .unwrap();
    let short_line = || {
        let mut line = DynamicMessage::new(line_type.clone());
        line.set_field_by_name("sku", text("x"));
        Value::Message(line)
    };
    let subject = instance(
        &schema,
        &[
            (
                "flags",
                Value::Map([(MapKey::Bool(true), short_line())].into()),
            ),
            (
                "small",
                Value::Map([(MapKey::I32(-1), short_line())].into()),
            ),
            (
                "large",
                Value::Map([(MapKey::I64(-2), short_line())].into()),
            ),
            (
                "unsigned",
                Value::Map([(MapKey::U32(3), short_line())].into()),
            ),
            ("huge", Value::Map([(MapKey::U64(4), short_line())].into())),
            (
                "plain",
                Value::Map([(MapKey::String("k".to_owned()), text("v"))].into()),
            ),
        ],
    );

    assert_eq!(
        violations(&schema, &subject)
            .into_iter()
            .map(|(field, _, _)| field)
            .collect::<Vec<_>>(),
        [
            "flags[true].sku",
            "small[-1].sku",
            "large[-2].sku",
            "unsigned[3].sku",
            "huge[4].sku"
        ]
    );
}

/// A copy of `buf/validate/validate.proto` whose `int32` bounds are doubles and whose `float` bounds are
/// integers.
const MISMATCHED_VALIDATE_PROTO: &str = r#"
syntax = "proto2";
package buf.validate;
import "google/protobuf/descriptor.proto";
extend google.protobuf.FieldOptions { optional FieldRules field = 1159; }
message FieldRules {
  oneof type {
    FloatRules float = 1;
    Int32Rules int32 = 3;
  }
}
message FloatRules { optional int32 gt = 4; }
message Int32Rules { optional double gt = 4; }
"#;

#[test]
fn a_bound_of_another_numeric_kind_than_the_value_is_never_satisfied() {
    let pool = crate::contract_descriptor::test_support::pool_of(&[
        (
            crate::schema_validation::test_support::VALIDATE_FILE,
            MISMATCHED_VALIDATE_PROTO,
        ),
        (
            crate::contract_descriptor::test_support::ORDERS_FILE,
            "syntax = \"proto3\";\npackage acme.orders.v1;\nimport \"buf/validate/validate.proto\";\n\
             message Subject {\n\
               int32 count = 1 [(buf.validate.field).int32.gt = 0.5];\n\
               float ratio = 2 [(buf.validate.field).float.gt = 1];\n\
             }",
        ),
    ]);
    let schema = PayloadSchema::new(pool.get_message_by_name("acme.orders.v1.Subject").unwrap())
        .expect("test schema builds");

    assert_eq!(
        violations(
            &schema,
            &instance(
                &schema,
                &[("count", Value::I32(5)), ("ratio", Value::F32(2.0))]
            )
        ),
        [
            (
                "count".to_owned(),
                "int32.gt".to_owned(),
                "value must be greater than 0.5".to_owned()
            ),
            (
                "ratio".to_owned(),
                "float.gt".to_owned(),
                "value must be greater than 1".to_owned()
            ),
        ]
    );
}
