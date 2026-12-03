use crate::contract_descriptor::ElementPath;
use crate::contract_descriptor::test_support::orders_pool;
use crate::schema_validation::test_support::{message, validated_pool};
use crate::schema_validation::{
    IgnoredValidateRule, PayloadSchema, ValidateRuleError, ValidateRuleErrorKind,
};

/// The rules a `Subject` schema of `body` ignores, as path and rule.
fn ignored(body: &str) -> Vec<(String, String)> {
    PayloadSchema::new(message(&validated_pool(body), "Subject"))
        .expect("test schema builds")
        .ignored_rules()
        .iter()
        .map(|ignored| (ignored.path.to_string(), ignored.rule.clone()))
        .collect()
}

/// The errors building a `Subject` schema of `body` reports.
fn errors(body: &str) -> Vec<ValidateRuleError> {
    PayloadSchema::new(message(&validated_pool(body), "Subject"))
        .map(|_| ())
        .expect_err("test schema does not build")
        .as_slice()
        .to_vec()
}

fn pair(path: &str, rule: &str) -> (String, String) {
    (path.to_owned(), rule.to_owned())
}

#[test]
fn the_enforced_subset_is_never_reported_as_ignored() {
    assert_eq!(
        ignored(
            r#"
enum Color { COLOR_UNSPECIFIED = 0; }
message Subject {
  string a = 1 [(buf.validate.field) = { required: true, string: { min_len: 1, max_len: 2, pattern: "x", in: ["x"], not_in: ["y"] } }];
  bytes b = 2 [(buf.validate.field).bytes = { min_len: 1, max_len: 2 }];
  int32 c = 3 [(buf.validate.field).int32 = { const: 1, gt: 0, lt: 2 }];
  double d = 4 [(buf.validate.field).double = { gte: 0, lte: 2 }];
  repeated string e = 5 [(buf.validate.field).repeated = { min_items: 1, max_items: 2 }];
  Color f = 6 [(buf.validate.field).enum.defined_only = true];
}
"#
        ),
        []
    );
}

#[test]
fn rules_outside_the_enforced_subset_are_ignored_and_listed() {
    assert_eq!(
        ignored(
            r#"
message Subject {
  option (buf.validate.message).cel = { id: "m", expression: "true" };
  oneof choice {
    option (buf.validate.oneof).required = true;
    string choice_id = 1;
  }
  string a = 2 [(buf.validate.field) = { cel: [{ id: "f", expression: "true" }], ignore: IGNORE_IF_ZERO_VALUE }];
  string b = 3 [(buf.validate.field).string = { prefix: "x", email: true }];
  int32 c = 4 [(buf.validate.field).int32 = { in: [1], not_in: [2] }];
  bool d = 5 [(buf.validate.field).bool.const = true];
  map<string, string> e = 6 [(buf.validate.field).map.min_pairs = 1];
  repeated string f = 7 [(buf.validate.field).repeated = { unique: true, items: { string: { min_len: 1 } } }];
  float g = 8 [(buf.validate.field).float.finite = true];
}
"#
        ),
        [
            pair("acme.orders.v1.Subject", "message.cel"),
            pair("acme.orders.v1.Subject.a", "cel"),
            pair("acme.orders.v1.Subject.a", "ignore"),
            pair("acme.orders.v1.Subject.b", "string.email"),
            pair("acme.orders.v1.Subject.b", "string.prefix"),
            pair("acme.orders.v1.Subject.c", "int32.in"),
            pair("acme.orders.v1.Subject.c", "int32.not_in"),
            pair("acme.orders.v1.Subject.choice", "oneof.required"),
            pair("acme.orders.v1.Subject.d", "bool"),
            pair("acme.orders.v1.Subject.e", "map"),
            pair("acme.orders.v1.Subject.f", "repeated.items"),
            pair("acme.orders.v1.Subject.f", "repeated.unique"),
            pair("acme.orders.v1.Subject.g", "float.finite"),
        ]
    );
}

#[test]
fn ignored_rules_of_nested_message_types_are_listed_too() {
    assert_eq!(
        ignored(
            r#"
message Line { string sku = 1 [(buf.validate.field).string.prefix = "s-"]; }
message Subject { repeated Line lines = 1; }
"#
        ),
        [pair("acme.orders.v1.Line.sku", "string.prefix")]
    );
}

#[test]
fn a_contract_without_protovalidate_has_no_rules() {
    let pool = orders_pool("message Subject { string id = 1; }");

    assert_eq!(
        PayloadSchema::new(pool.get_message_by_name("acme.orders.v1.Subject").unwrap())
            .map(|schema| schema.ignored_rules().to_vec()),
        Ok(Vec::<IgnoredValidateRule>::new())
    );
}

#[test]
fn rules_for_another_scalar_type_are_an_error() {
    assert_eq!(
        errors("message Subject { int64 id = 1 [(buf.validate.field).int32.gt = 0]; }"),
        [ValidateRuleError {
            path: ElementPath::literal("acme.orders.v1.Subject.id"),
            kind: ValidateRuleErrorKind::RulesForAnotherType {
                rules: "int32".to_owned(),
                field_type: "int64".to_owned(),
            },
        }]
    );
}

#[test]
fn scalar_rules_on_a_repeated_field_are_an_error() {
    assert_eq!(
        errors(
            "message Subject { repeated string ids = 1 [(buf.validate.field).string.min_len = 1]; }"
        ),
        [ValidateRuleError {
            path: ElementPath::literal("acme.orders.v1.Subject.ids"),
            kind: ValidateRuleErrorKind::RulesForAnotherType {
                rules: "string".to_owned(),
                field_type: "repeated string".to_owned(),
            },
        }]
    );
}

#[test]
fn repeated_rules_on_a_singular_field_are_an_error() {
    assert_eq!(
        errors("message Subject { string id = 1 [(buf.validate.field).repeated.min_items = 1]; }"),
        [ValidateRuleError {
            path: ElementPath::literal("acme.orders.v1.Subject.id"),
            kind: ValidateRuleErrorKind::RulesForAnotherType {
                rules: "repeated".to_owned(),
                field_type: "string".to_owned(),
            },
        }]
    );
}

#[test]
fn enum_rules_on_a_message_field_are_an_error() {
    assert_eq!(
        errors(
            "message Item {}\nmessage Subject { Item item = 1 [(buf.validate.field).enum.defined_only = true]; }"
        ),
        [ValidateRuleError {
            path: ElementPath::literal("acme.orders.v1.Subject.item"),
            kind: ValidateRuleErrorKind::RulesForAnotherType {
                rules: "enum".to_owned(),
                field_type: "acme.orders.v1.Item".to_owned(),
            },
        }]
    );
}

#[test]
fn an_invalid_pattern_is_an_error() {
    assert_eq!(
        errors(
            r#"message Subject { string id = 1 [(buf.validate.field).string.pattern = "[a-"]; }"#
        ),
        [ValidateRuleError {
            path: ElementPath::literal("acme.orders.v1.Subject.id"),
            kind: ValidateRuleErrorKind::InvalidPattern {
                pattern: "[a-".to_owned(),
                reason: regex::Regex::new(&String::from("[a-"))
                    .unwrap_err()
                    .to_string(),
            },
        }]
    );
}

#[test]
fn rule_error_messages_name_the_field_and_the_problem() {
    assert_eq!(
        [
            ValidateRuleError {
                path: ElementPath::literal("a.B.c"),
                kind: ValidateRuleErrorKind::RulesForAnotherType {
                    rules: "int32".to_owned(),
                    field_type: "int64".to_owned(),
                },
            }
            .to_string(),
            ValidateRuleError {
                path: ElementPath::literal("a.B.c"),
                kind: ValidateRuleErrorKind::InvalidPattern {
                    pattern: "(".to_owned(),
                    reason: "unclosed group".to_owned(),
                },
            }
            .to_string(),
            IgnoredValidateRule {
                path: ElementPath::literal("a.B.c"),
                rule: "string.prefix".to_owned(),
            }
            .to_string(),
        ],
        [
            "a.B.c: buf.validate int32 rules on a int64 field",
            "a.B.c: buf.validate pattern `(` does not compile: unclosed group",
            "a.B.c: buf.validate rule string.prefix is not enforced and is ignored",
        ]
    );
}

#[test]
fn unenforced_bytes_and_enum_rules_are_ignored() {
    assert_eq!(
        ignored(
            r#"
enum Color { COLOR_UNSPECIFIED = 0; }
message Subject {
  bytes token = 1 [(buf.validate.field).bytes.const = "x"];
  Color color = 2 [(buf.validate.field).enum.const = 0];
}
"#
        ),
        [
            pair("acme.orders.v1.Subject.color", "enum.const"),
            pair("acme.orders.v1.Subject.token", "bytes.const"),
        ]
    );
}

#[test]
fn rules_on_a_bool_or_map_field_of_another_type_are_an_error() {
    assert_eq!(
        errors(
            "message Subject {\n\
               bool flag = 1 [(buf.validate.field).string.min_len = 1];\n\
               map<string, string> labels = 2 [(buf.validate.field).string.min_len = 1];\n\
             }"
        ),
        [
            ValidateRuleError {
                path: ElementPath::literal("acme.orders.v1.Subject.flag"),
                kind: ValidateRuleErrorKind::RulesForAnotherType {
                    rules: "string".to_owned(),
                    field_type: "bool".to_owned(),
                },
            },
            ValidateRuleError {
                path: ElementPath::literal("acme.orders.v1.Subject.labels"),
                kind: ValidateRuleErrorKind::RulesForAnotherType {
                    rules: "string".to_owned(),
                    field_type: "map".to_owned(),
                },
            },
        ]
    );
}
