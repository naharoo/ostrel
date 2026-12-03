use ostrel_config::ByteSize;
use prost_reflect::Value;
use prost_reflect::prost::Message as _;

use super::*;
use crate::contract_descriptor::ElementPath;
use crate::schema_validation::test_support::{instance, message, schema, validated_pool};

const ORDER: &str = r"
message Order {
  string id = 1 [(buf.validate.field).string.min_len = 3];
  int32 quantity = 2 [(buf.validate.field).int32.gt = 0];
}
";

fn order(id: &str, quantity: i32) -> Vec<u8> {
    let schema = schema(ORDER, "Order");
    instance(
        &schema,
        &[
            ("id", Value::String(id.to_owned())),
            ("quantity", Value::I32(quantity)),
        ],
    )
    .encode_to_vec()
}

#[test]
fn a_payload_within_the_limit_that_satisfies_its_rules_decodes() {
    let schema = schema(ORDER, "Order");
    let payload = order("o-1", 2);

    let decoded = schema
        .validate(&payload, ByteSize::from_kib(1))
        .expect("the payload is valid");

    assert_eq!(decoded.encode_to_vec(), payload);
}

#[test]
fn a_payload_of_exactly_the_limit_is_accepted() {
    let schema = schema(ORDER, "Order");
    let payload = order("o-1", 2);
    let limit = ByteSize::from_bytes(u64::try_from(payload.len()).unwrap());

    assert_eq!(
        schema
            .validate(&payload, limit)
            .map(|decoded| decoded.encode_to_vec()),
        Ok(payload)
    );
}

#[test]
fn a_payload_over_the_limit_is_too_large_before_it_is_decoded() {
    let schema = schema(ORDER, "Order");
    let payload = [0xFF_u8; 5];

    assert_eq!(
        schema.validate(&payload, ByteSize::from_bytes(4)),
        Err(PayloadError::TooLarge {
            size: 5,
            limit: ByteSize::from_bytes(4),
        })
    );
}

#[test]
fn a_payload_that_does_not_decode_as_the_message_is_undecodable() {
    let schema = schema(ORDER, "Order");
    let payload = b"abc".as_slice();
    let expected = DynamicMessage::decode(schema.message().clone(), payload).unwrap_err();

    assert_eq!(
        schema.validate(payload, ByteSize::from_kib(1)),
        Err(PayloadError::Undecodable(expected))
    );
}

#[test]
fn a_payload_breaking_rules_reports_every_violation_in_field_order() {
    let schema = schema(ORDER, "Order");

    assert_eq!(
        schema.validate(&order("ab", 0), ByteSize::from_kib(1)),
        Err(PayloadError::Constraints(
            ConstraintViolations::new(vec![
                ConstraintViolation {
                    field: "id".to_owned(),
                    rule: "string.min_len".to_owned(),
                    message: "value length must be at least 3 characters".to_owned(),
                },
                ConstraintViolation {
                    field: "quantity".to_owned(),
                    rule: "int32.gt".to_owned(),
                    message: "value must be greater than 0".to_owned(),
                },
            ])
            .unwrap()
        ))
    );
}

#[test]
fn unknown_fields_never_fail_validation_and_are_passed_through() {
    let schema = schema(ORDER, "Order");
    let mut payload = order("o-1", 2);
    // Field 99, varint 1: a field a caller slightly ahead of the registry may send.
    payload.extend_from_slice(&[0x98, 0x06, 0x01]);

    let decoded = schema
        .validate(&payload, ByteSize::from_kib(1))
        .expect("unknown fields are not a violation");

    assert_eq!(decoded.encode_to_vec(), payload);
}

#[test]
fn checking_a_message_of_another_type_is_a_type_mismatch() {
    let pool = validated_pool(&format!("{ORDER}\nmessage Other {{}}"));
    let schema = PayloadSchema::new(message(&pool, "Order")).unwrap();
    let other = DynamicMessage::new(message(&pool, "Other"));

    assert_eq!(
        schema.check(&other),
        Err(PayloadError::MessageTypeMismatch {
            expected: "acme.orders.v1.Order".to_owned(),
            found: "acme.orders.v1.Other".to_owned(),
        })
    );
}

#[test]
fn check_accepts_a_valid_message_decoded_elsewhere() {
    let schema = schema(ORDER, "Order");
    let valid = instance(
        &schema,
        &[
            ("id", Value::String("o-1".to_owned())),
            ("quantity", Value::I32(1)),
        ],
    );

    assert_eq!(schema.check(&valid), Ok(()));
}

#[test]
fn a_message_without_rules_accepts_any_value() {
    let schema = schema(
        "message Plain { string id = 1; repeated int32 counts = 2; }",
        "Plain",
    );

    assert_eq!(
        (
            schema.check(&instance(&schema, &[])),
            schema.ignored_rules()
        ),
        (Ok(()), [].as_slice())
    );
}

#[test]
fn recursive_message_types_build_and_validate() {
    let schema = schema(
        r"
message Node {
  string name = 1 [(buf.validate.field).string.min_len = 1];
  repeated Node children = 2;
}
",
        "Node",
    );
    let child = DynamicMessage::new(schema.message().clone());
    let parent = instance(
        &schema,
        &[
            ("name", Value::String("root".to_owned())),
            ("children", Value::List(vec![Value::Message(child)])),
        ],
    );

    assert_eq!(
        schema.check(&parent),
        Err(PayloadError::Constraints(
            ConstraintViolations::new(vec![ConstraintViolation {
                field: "children[0].name".to_owned(),
                rule: "string.min_len".to_owned(),
                message: "value length must be at least 1 characters".to_owned(),
            }])
            .unwrap()
        ))
    );
}

#[test]
fn building_a_schema_reports_every_rule_it_cannot_enforce() {
    let pool = validated_pool(
        r#"
message Order {
  string id = 1 [(buf.validate.field).string.pattern = "("];
  int64 quantity = 2 [(buf.validate.field).string.min_len = 1];
}
"#,
    );

    assert_eq!(
        PayloadSchema::new(message(&pool, "Order")).map(|schema| schema.ignored_rules().to_vec()),
        Err(ValidateRuleErrors::new(vec![
            ValidateRuleError {
                path: ElementPath::literal("acme.orders.v1.Order.id"),
                kind: ValidateRuleErrorKind::InvalidPattern {
                    pattern: "(".to_owned(),
                    reason: regex::Regex::new(&String::from("("))
                        .unwrap_err()
                        .to_string(),
                },
            },
            ValidateRuleError {
                path: ElementPath::literal("acme.orders.v1.Order.quantity"),
                kind: ValidateRuleErrorKind::RulesForAnotherType {
                    rules: "string".to_owned(),
                    field_type: "int64".to_owned(),
                },
            },
        ])
        .unwrap())
    );
}

#[test]
fn the_schema_lists_the_rules_it_ignores() {
    let schema = schema(
        r#"
message Order {
  string id = 1 [(buf.validate.field).string.prefix = "o-"];
}
"#,
        "Order",
    );

    assert_eq!(
        schema.ignored_rules(),
        [IgnoredValidateRule {
            path: ElementPath::literal("acme.orders.v1.Order.id"),
            rule: "string.prefix".to_owned(),
        }]
    );
}

#[test]
fn payload_error_messages_say_what_failed() {
    let violations = ConstraintViolations::new(vec![ConstraintViolation {
        field: "id".to_owned(),
        rule: "required".to_owned(),
        message: "value is required".to_owned(),
    }])
    .unwrap();

    assert_eq!(
        [
            PayloadError::TooLarge {
                size: 5,
                limit: ByteSize::from_bytes(4),
            }
            .to_string(),
            PayloadError::Constraints(violations).to_string(),
            PayloadError::MessageTypeMismatch {
                expected: "a.A".to_owned(),
                found: "b.B".to_owned(),
            }
            .to_string(),
        ],
        [
            "payload is 5 bytes, over the limit of 4 bytes",
            "payload breaks its validation rules: id: value is required (required)",
            "expected a a.A message, found b.B",
        ]
    );
}
