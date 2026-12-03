use super::*;
use crate::op_policy::{IdempotencyKeySource, SourceLayer, Sourced, builtin_policy};
use crate::semantic_rules::SemanticRule;
use crate::semantic_rules::test_contracts::{described, fixture_method, from_op};

const CREATE_KEY_FIELD: &str = "acme.orders.v1.Orders/Create#ostrel.op.idempotency.key_field";

fn key_field_violations(path: &str) -> Vec<SemanticViolation> {
    let method = fixture_method("Create");
    let mut policy = builtin_policy();
    policy.idempotency.key_source = from_op(Some(IdempotencyKeySource::Field(path.to_owned())));
    violations(&ResolvedOp::new(&method, &policy))
}

fn messages(path: &str) -> Vec<String> {
    key_field_violations(path)
        .into_iter()
        .map(|violation| {
            assert_eq!(violation.rule, SemanticRule::IdempotencyField);
            assert_eq!(violation.path.as_str(), CREATE_KEY_FIELD);
            violation.message
        })
        .collect()
}

#[test]
fn op_without_a_key_field_breaks_no_key_field_rule() {
    let method = fixture_method("Create");
    let mut policy = builtin_policy();

    assert_eq!(violations(&ResolvedOp::new(&method, &policy)), []);

    policy.idempotency.key_source = from_op(Some(IdempotencyKeySource::Header));
    assert_eq!(violations(&ResolvedOp::new(&method, &policy)), []);
}

#[test]
fn key_field_of_type_string_bytes_or_any_integer_passes() {
    for path in [
        "order_id",
        "token",
        "i32",
        "i64",
        "u32",
        "u64",
        "s32",
        "s64",
        "f32",
        "f64",
        "sf32",
        "sf64",
        "optional_sequence",
        "choice_id",
    ] {
        assert_eq!(key_field_violations(path), [], "key field {path}");
    }
}

#[test]
fn key_field_through_singular_message_fields_passes() {
    assert_eq!(key_field_violations("meta.request_id"), []);
    assert_eq!(key_field_violations("meta.sequence"), []);
}

#[test]
fn empty_key_field_breaks_idempotency_field() {
    assert_eq!(messages(""), ["key field path is empty"]);
}

#[test]
fn key_field_with_an_empty_segment_breaks_idempotency_field() {
    for path in ["meta..request_id", "meta.", ".order_id"] {
        assert_eq!(
            messages(path),
            [format!("key field `{path}` has an empty segment")],
            "key field {path}"
        );
    }
}

#[test]
fn key_field_naming_no_field_breaks_idempotency_field() {
    assert_eq!(
        messages("missing"),
        ["key field `missing`: `acme.orders.v1.Request` has no field `missing`"]
    );
    assert_eq!(
        messages("meta.missing"),
        ["key field `meta.missing`: `acme.orders.v1.Meta` has no field `missing`"]
    );
}

#[test]
fn key_field_is_matched_by_protobuf_name_not_json_name() {
    assert_eq!(
        messages("orderId"),
        ["key field `orderId`: `acme.orders.v1.Request` has no field `orderId`"]
    );
}

#[test]
fn key_field_of_a_type_other_than_string_bytes_or_integer_breaks_idempotency_field() {
    let cases = [
        ("flag", "bool"),
        ("amount", "double"),
        ("ratio", "float"),
        ("kind", "acme.orders.v1.Kind"),
        ("meta", "acme.orders.v1.Meta"),
    ];
    for (path, type_name) in cases {
        assert_eq!(
            messages(path),
            [format!(
                "key field `{path}`: `acme.orders.v1.Request.{path}` is `{type_name}`, not a string, bytes or integer field"
            )],
            "key field {path}"
        );
    }
}

#[test]
fn repeated_key_field_breaks_idempotency_field() {
    assert_eq!(
        messages("ids"),
        ["key field `ids`: `acme.orders.v1.Request.ids` is repeated"]
    );
    assert_eq!(
        messages("meta.tags"),
        ["key field `meta.tags`: `acme.orders.v1.Meta.tags` is repeated"]
    );
}

#[test]
fn map_key_field_breaks_idempotency_field() {
    assert_eq!(
        messages("attributes"),
        ["key field `attributes`: `acme.orders.v1.Request.attributes` is a map"]
    );
    assert_eq!(
        messages("meta.labels"),
        ["key field `meta.labels`: `acme.orders.v1.Meta.labels` is a map"]
    );
}

#[test]
fn key_field_through_a_repeated_message_breaks_idempotency_field() {
    assert_eq!(
        messages("history.request_id"),
        ["key field `history.request_id`: `acme.orders.v1.Request.history` is repeated"]
    );
}

#[test]
fn key_field_through_a_map_breaks_idempotency_field() {
    assert_eq!(
        messages("attributes.key"),
        ["key field `attributes.key`: `acme.orders.v1.Request.attributes` is a map"]
    );
}

#[test]
fn key_field_through_a_scalar_breaks_idempotency_field() {
    assert_eq!(
        messages("order_id.length"),
        [
            "key field `order_id.length`: `acme.orders.v1.Request.order_id` is `string`, not a message"
        ]
    );
}

#[test]
fn key_field_from_service_defaults_points_at_the_service() {
    let method = fixture_method("Create");
    let mut policy = builtin_policy();
    policy.idempotency.key_source = Sourced::new(
        Some(IdempotencyKeySource::Field("flag".to_owned())),
        SourceLayer::Service,
    );

    assert_eq!(
        described(&violations(&ResolvedOp::new(&method, &policy))),
        [(
            SemanticRule::IdempotencyField,
            "acme.orders.v1.Orders#ostrel.service_defaults.idempotency.key_field",
            "key field `flag`: `acme.orders.v1.Request.flag` is `bool`, not a string, bytes or integer field"
        )]
    );
}

#[test]
fn key_field_through_any_non_message_field_breaks_idempotency_field() {
    let cases = [
        ("order_id", "string"),
        ("token", "bytes"),
        ("i32", "int32"),
        ("i64", "int64"),
        ("u32", "uint32"),
        ("u64", "uint64"),
        ("s32", "sint32"),
        ("s64", "sint64"),
        ("f32", "fixed32"),
        ("f64", "fixed64"),
        ("sf32", "sfixed32"),
        ("sf64", "sfixed64"),
        ("flag", "bool"),
        ("amount", "double"),
        ("ratio", "float"),
        ("kind", "acme.orders.v1.Kind"),
    ];
    for (field, type_name) in cases {
        let path = format!("{field}.inner");
        assert_eq!(
            messages(&path),
            [format!(
                "key field `{path}`: `acme.orders.v1.Request.{field}` is `{type_name}`, not a message"
            )],
            "key field {path}"
        );
    }
}
