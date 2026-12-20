use std::collections::BTreeMap;
use std::time::Duration;

use cel::common::types::CelStruct;
use cel::objects::Opaque;
use chrono::TimeZone;
use ostrel_gateway_proto::identifiers::CallId;
use prost_reflect::MessageDescriptor;

use super::super::test_support::{empty, message, order, scalars};
use super::*;

fn entries(value: &Value) -> &HashMap<Key, Value> {
    let Value::Map(map) = value else {
        panic!("expected a map, found {value:?}");
    };
    &map.map
}

fn get<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    entries(value).get(&Key::from(name))
}

fn string(value: &str) -> Value {
    Value::from(value)
}

fn strings(values: &[&str]) -> Value {
    Value::List(Arc::new(values.iter().map(|value| string(value)).collect()))
}

fn string_map(entries: &[(&str, Value)]) -> Value {
    Value::from(
        entries
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect::<HashMap<_, _>>(),
    )
}

fn with_fields(descriptor: MessageDescriptor, fields: &[(&str, FieldValue)]) -> DynamicMessage {
    let mut message = empty(descriptor);
    for (name, value) in fields {
        message.set_field_by_name(name, value.clone());
    }
    message
}

fn order_with(fields: &[(&str, FieldValue)]) -> Value {
    request_value(&with_fields(order(), fields)).unwrap()
}

fn item(sku: &str) -> FieldValue {
    FieldValue::Message(with_fields(
        message("ostrel.test.v1.Item"),
        &[("sku", FieldValue::String(sku.to_owned()))],
    ))
}

fn seconds_and_nanos_message(full_name: &str, seconds: i64, nanos: i32) -> FieldValue {
    FieldValue::Message(with_fields(
        message(full_name),
        &[
            ("seconds", FieldValue::I64(seconds)),
            ("nanos", FieldValue::I32(nanos)),
        ],
    ))
}

fn timestamp_field(seconds: i64, nanos: i32) -> FieldValue {
    seconds_and_nanos_message("google.protobuf.Timestamp", seconds, nanos)
}

fn duration_field(seconds: i64, nanos: i32) -> FieldValue {
    seconds_and_nanos_message("google.protobuf.Duration", seconds, nanos)
}

fn utc(seconds: i64, nanos: u32) -> Value {
    Value::Timestamp(Utc.timestamp_opt(seconds, nanos).unwrap().fixed_offset())
}

fn op() -> OpId {
    "acme.orders.v1.Orders/PlaceOrder".parse().unwrap()
}

// Request: scalars

#[test]
fn unset_scalars_are_present_with_their_defaults() {
    let request = request_value(&empty(scalars())).unwrap();

    let expected: HashMap<Key, Value> = [
        ("f_double", Value::Float(0.0)),
        ("f_float", Value::Float(0.0)),
        ("f_int32", Value::Int(0)),
        ("f_int64", Value::Int(0)),
        ("f_uint32", Value::UInt(0)),
        ("f_uint64", Value::UInt(0)),
        ("f_sint32", Value::Int(0)),
        ("f_sint64", Value::Int(0)),
        ("f_fixed32", Value::UInt(0)),
        ("f_fixed64", Value::UInt(0)),
        ("f_sfixed32", Value::Int(0)),
        ("f_sfixed64", Value::Int(0)),
        ("f_bool", Value::Bool(false)),
        ("f_string", string("")),
        ("f_bytes", Value::Bytes(Arc::new(Vec::new()))),
        ("f_enum", Value::Int(0)),
    ]
    .into_iter()
    .map(|(name, value)| (Key::from(name), value))
    .collect();
    assert_eq!(entries(&request), &expected);
}

#[test]
fn set_scalars_keep_their_values_as_cel_types() {
    let request = request_value(&with_fields(
        scalars(),
        &[
            ("f_double", FieldValue::F64(2.25)),
            ("f_float", FieldValue::F32(1.5)),
            ("f_int32", FieldValue::I32(-3)),
            ("f_sint64", FieldValue::I64(i64::MIN)),
            ("f_uint32", FieldValue::U32(u32::MAX)),
            ("f_fixed64", FieldValue::U64(u64::MAX)),
            ("f_bool", FieldValue::Bool(true)),
            ("f_string", FieldValue::String("text".to_owned())),
            ("f_bytes", FieldValue::Bytes(vec![1, 2].into())),
        ],
    ))
    .unwrap();

    assert_eq!(get(&request, "f_double"), Some(&Value::Float(2.25)));
    assert_eq!(get(&request, "f_float"), Some(&Value::Float(1.5)));
    assert_eq!(get(&request, "f_int32"), Some(&Value::Int(-3)));
    assert_eq!(get(&request, "f_sint64"), Some(&Value::Int(i64::MIN)));
    assert_eq!(
        get(&request, "f_uint32"),
        Some(&Value::UInt(u64::from(u32::MAX)))
    );
    assert_eq!(get(&request, "f_fixed64"), Some(&Value::UInt(u64::MAX)));
    assert_eq!(get(&request, "f_bool"), Some(&Value::Bool(true)));
    assert_eq!(get(&request, "f_string"), Some(&string("text")));
    assert_eq!(
        get(&request, "f_bytes"),
        Some(&Value::Bytes(Arc::new(vec![1, 2])))
    );
}

#[test]
fn enums_are_their_numbers() {
    let known = request_value(&with_fields(
        scalars(),
        &[("f_enum", FieldValue::EnumNumber(2))],
    ))
    .unwrap();
    let unknown = request_value(&with_fields(
        scalars(),
        &[("f_enum", FieldValue::EnumNumber(99))],
    ))
    .unwrap();

    assert_eq!(get(&known, "f_enum"), Some(&Value::Int(2)));
    assert_eq!(get(&unknown, "f_enum"), Some(&Value::Int(99)));
}

// Request: presence

#[test]
fn unset_message_field_is_absent() {
    let request = order_with(&[]);

    assert_eq!(get(&request, "address"), None);
    assert_eq!(get(&request, "placed_at"), None);
    assert_eq!(get(&request, "note"), None);
}

#[test]
fn set_message_field_is_a_map_by_field_name() {
    let address = with_fields(
        message("ostrel.test.v1.Address"),
        &[("city", FieldValue::String("Yerevan".to_owned()))],
    );

    let request = order_with(&[("address", FieldValue::Message(address))]);

    assert_eq!(
        get(&request, "address"),
        Some(&string_map(&[("city", string("Yerevan"))]))
    );
}

#[test]
fn set_message_field_at_its_defaults_is_present() {
    let request = order_with(&[(
        "address",
        FieldValue::Message(empty(message("ostrel.test.v1.Address"))),
    )]);

    assert_eq!(
        get(&request, "address"),
        Some(&string_map(&[("city", string(""))]))
    );
}

#[test]
fn optional_field_is_present_only_while_set() {
    assert_eq!(get(&order_with(&[]), "coupon"), None);
    assert_eq!(
        get(
            &order_with(&[("coupon", FieldValue::String(String::new()))]),
            "coupon"
        ),
        Some(&string(""))
    );
}

#[test]
fn only_the_set_oneof_member_is_present() {
    let unset = order_with(&[]);
    let card = order_with(&[("card", FieldValue::String("tok".to_owned()))]);

    assert_eq!(get(&unset, "card"), None);
    assert_eq!(get(&unset, "invoice"), None);
    assert_eq!(get(&card, "card"), Some(&string("tok")));
    assert_eq!(get(&card, "invoice"), None);
}

#[test]
fn implicit_presence_scalar_is_present_while_unset() {
    assert_eq!(get(&order_with(&[]), "id"), Some(&string("")));
}

// Request: repeated and map fields

#[test]
fn repeated_fields_are_lists_and_empty_while_unset() {
    assert_eq!(get(&order_with(&[]), "labels"), Some(&strings(&[])));
    assert_eq!(
        get(
            &order_with(&[(
                "labels",
                FieldValue::List(vec![
                    FieldValue::String("a".to_owned()),
                    FieldValue::String("b".to_owned()),
                ]),
            )]),
            "labels"
        ),
        Some(&strings(&["a", "b"]))
    );
}

#[test]
fn repeated_messages_are_lists_of_maps() {
    let request = order_with(&[("items", FieldValue::List(vec![item("sku-1")]))]);

    assert_eq!(
        get(&request, "items"),
        Some(&Value::List(Arc::new(vec![string_map(&[
            ("sku", string("sku-1")),
            ("count", Value::Int(0)),
        ])])))
    );
}

#[test]
fn map_fields_are_maps_and_empty_while_unset() {
    let request = order_with(&[(
        "tags",
        FieldValue::Map(HashMap::from([(
            MapKey::String("team".to_owned()),
            FieldValue::String("orders".to_owned()),
        )])),
    )]);

    assert_eq!(
        get(&order_with(&[]), "tags"),
        Some(&Value::from(HashMap::<Key, Value>::new()))
    );
    assert_eq!(
        get(&request, "tags"),
        Some(&string_map(&[("team", string("orders"))]))
    );
}

#[test]
fn map_keys_keep_their_cel_type() {
    let one =
        |key: MapKey| FieldValue::Map(HashMap::from([(key, FieldValue::String("v".to_owned()))]));
    let request = order_with(&[
        ("by_flag", one(MapKey::Bool(true))),
        ("by_int64", one(MapKey::I64(-5))),
        ("by_uint32", one(MapKey::U32(7))),
        ("by_uint64", one(MapKey::U64(u64::MAX))),
        (
            "by_position",
            FieldValue::Map(HashMap::from([(MapKey::I32(1), item("sku-1"))])),
        ),
    ]);

    let keys = |field: &str| -> Vec<Key> {
        entries(get(&request, field).unwrap())
            .keys()
            .cloned()
            .collect()
    };
    assert_eq!(keys("by_flag"), [Key::Bool(true)]);
    assert_eq!(keys("by_int64"), [Key::Int(-5)]);
    assert_eq!(keys("by_uint32"), [Key::Uint(7)]);
    assert_eq!(keys("by_uint64"), [Key::Uint(u64::MAX)]);
    assert_eq!(keys("by_position"), [Key::Int(1)]);
}

// Request: well-known types

#[test]
fn timestamp_field_is_a_cel_timestamp() {
    let request = order_with(&[("placed_at", timestamp_field(1, 5))]);

    assert_eq!(get(&request, "placed_at"), Some(&utc(1, 5)));
}

#[test]
fn timestamp_before_the_epoch_is_a_cel_timestamp() {
    let request = order_with(&[("placed_at", timestamp_field(-1, 0))]);

    assert_eq!(get(&request, "placed_at"), Some(&utc(-1, 0)));
}

#[test]
fn timestamp_with_out_of_range_seconds_fails() {
    let request = with_fields(order(), &[("placed_at", timestamp_field(i64::MAX, 0))]);

    assert_eq!(
        request_value(&request),
        Err(EvaluationError::Failed {
            message: format!("timestamp {}s 0ns is out of range", i64::MAX),
            source: EvaluationFailure::invalid_value(format!(
                "timestamp {}s 0ns is out of range",
                i64::MAX
            )),
        })
    );
}

#[test]
fn timestamp_with_negative_nanos_fails() {
    let request = with_fields(order(), &[("placed_at", timestamp_field(0, -1))]);

    assert_eq!(
        request_value(&request),
        Err(EvaluationError::Failed {
            message: "timestamp 0s -1ns is out of range".to_owned(),
            source: EvaluationFailure::invalid_value("timestamp 0s -1ns is out of range"),
        })
    );
}

#[test]
fn duration_field_is_a_cel_duration() {
    let positive = order_with(&[("hold_for", duration_field(90, 5))]);
    let negative = order_with(&[("hold_for", duration_field(-1, -500_000_000))]);

    assert_eq!(
        get(&positive, "hold_for"),
        Some(&Value::Duration(
            TimeDelta::seconds(90) + TimeDelta::nanoseconds(5)
        ))
    );
    assert_eq!(
        get(&negative, "hold_for"),
        Some(&Value::Duration(TimeDelta::milliseconds(-1_500)))
    );
}

#[test]
fn duration_with_out_of_range_seconds_fails() {
    let request = with_fields(order(), &[("hold_for", duration_field(i64::MAX, 0))]);

    assert_eq!(
        request_value(&request),
        Err(EvaluationError::Failed {
            message: format!("duration {}s 0ns is out of range", i64::MAX),
            source: EvaluationFailure::invalid_value(format!(
                "duration {}s 0ns is out of range",
                i64::MAX
            )),
        })
    );
}

fn out_of_range_timestamp() -> Result<Value, EvaluationError> {
    Err(EvaluationError::Failed {
        message: format!("timestamp {}s 0ns is out of range", i64::MIN),
        source: EvaluationFailure::invalid_value(format!(
            "timestamp {}s 0ns is out of range",
            i64::MIN
        )),
    })
}

#[test]
fn out_of_range_list_element_fails_the_whole_request() {
    let request = with_fields(
        order(),
        &[(
            "history",
            FieldValue::List(vec![timestamp_field(0, 0), timestamp_field(i64::MIN, 0)]),
        )],
    );

    assert_eq!(request_value(&request), out_of_range_timestamp());
}

#[test]
fn out_of_range_map_value_fails_the_whole_request() {
    let request = with_fields(
        order(),
        &[(
            "deadlines",
            FieldValue::Map(HashMap::from([(
                MapKey::String("ship".to_owned()),
                timestamp_field(i64::MIN, 0),
            )])),
        )],
    );

    assert_eq!(request_value(&request), out_of_range_timestamp());
}

#[test]
fn repeated_and_map_timestamps_are_cel_timestamps() {
    let request = order_with(&[
        ("history", FieldValue::List(vec![timestamp_field(2, 0)])),
        (
            "deadlines",
            FieldValue::Map(HashMap::from([(
                MapKey::String("ship".to_owned()),
                timestamp_field(3, 0),
            )])),
        ),
    ]);

    assert_eq!(
        get(&request, "history"),
        Some(&Value::List(Arc::new(vec![utc(2, 0)])))
    );
    assert_eq!(
        get(&request, "deadlines"),
        Some(&string_map(&[("ship", utc(3, 0))]))
    );
}

#[test]
fn wrapper_field_is_a_plain_message() {
    let note = with_fields(
        message("google.protobuf.StringValue"),
        &[("value", FieldValue::String("fragile".to_owned()))],
    );

    let request = order_with(&[("note", FieldValue::Message(note))]);

    assert_eq!(
        get(&request, "note"),
        Some(&string_map(&[("value", string("fragile"))]))
    );
}

#[test]
fn timestamp_request_is_a_cel_timestamp() {
    let request = with_fields(
        message("google.protobuf.Timestamp"),
        &[("seconds", FieldValue::I64(60))],
    );

    assert_eq!(request_value(&request), Ok(utc(60, 0)));
}

// Identities

#[test]
fn now_is_a_utc_timestamp() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_millis(1_500);

    assert_eq!(timestamp(now), utc(1, 500_000_000));
}

#[test]
fn client_is_its_id_and_labels() {
    let client = ClientIdentity {
        id: "billing".to_owned(),
        labels: BTreeMap::from([("team".to_owned(), "finance".to_owned())]),
    };

    assert_eq!(
        client_value(&client),
        string_map(&[
            ("id", string("billing")),
            ("labels", string_map(&[("team", string("finance"))])),
        ])
    );
}

#[test]
fn default_client_has_an_empty_id_and_no_labels() {
    assert_eq!(
        client_value(&ClientIdentity::default()),
        string_map(&[("id", string("")), ("labels", string_map(&[]))])
    );
}

#[test]
fn attributes_keep_each_value_kind() {
    let attributes: Attributes = [
        (
            "tenant".to_owned(),
            AttributeValue::String("acme".to_owned()),
        ),
        (
            "roles".to_owned(),
            AttributeValue::StringList(vec!["admin".to_owned(), "ops".to_owned()]),
        ),
        ("verified".to_owned(), AttributeValue::Bool(true)),
        ("level".to_owned(), AttributeValue::Int(-2)),
    ]
    .into_iter()
    .collect();

    assert_eq!(
        attributes_value(&attributes),
        string_map(&[
            ("tenant", string("acme")),
            ("roles", strings(&["admin", "ops"])),
            ("verified", Value::Bool(true)),
            ("level", Value::Int(-2)),
        ])
    );
}

#[test]
fn no_attributes_are_an_empty_map() {
    assert_eq!(attributes_value(&Attributes::default()), string_map(&[]));
}

#[test]
fn op_is_its_id_package_service_and_method() {
    assert_eq!(
        op_value(&op()),
        string_map(&[
            ("id", string("acme.orders.v1.Orders/PlaceOrder")),
            ("package", string("acme.orders.v1")),
            ("service", string("Orders")),
            ("method", string("PlaceOrder")),
        ])
    );
}

#[test]
fn call_is_its_identity_fields_as_strings() {
    let id = CallId::generate();
    let call = CallIdentity {
        id,
        op: op(),
        tenant: "acme".to_owned(),
        scope: "tenant:acme".to_owned(),
        client_id: "billing".to_owned(),
        user_issuer: "https://idp".to_owned(),
        user_subject: "alice".to_owned(),
    };

    assert_eq!(
        call_value(&call),
        string_map(&[
            ("id", string(&id.to_string())),
            ("op", string("acme.orders.v1.Orders/PlaceOrder")),
            ("tenant", string("acme")),
            ("scope", string("tenant:acme")),
            ("client_id", string("billing")),
            ("user_issuer", string("https://idp")),
            ("user_subject", string("alice")),
        ])
    );
}

#[test]
fn probe_op_and_call_have_every_field_empty() {
    let empty_fields = |names: &[&str]| -> Value {
        string_map(
            &names
                .iter()
                .map(|name| (*name, string("")))
                .collect::<Vec<_>>(),
        )
    };

    assert_eq!(empty_op_value(), empty_fields(&OP_FIELDS));
    assert_eq!(empty_call_value(), empty_fields(&CALL_FIELDS));
}

#[test]
fn group_is_its_name() {
    assert_eq!(
        group_value(&"orders-eu".parse().unwrap()),
        string("orders-eu")
    );
}

#[test]
fn caller_is_its_client_user_tenant_and_scope() {
    let caller = CallerIdentity {
        client: ClientIdentity {
            id: "billing".to_owned(),
            labels: BTreeMap::new(),
        },
        user: [("sub".to_owned(), AttributeValue::String("alice".to_owned()))]
            .into_iter()
            .collect(),
        tenant: "acme".to_owned(),
        scope: "user:alice".to_owned(),
    };

    assert_eq!(
        caller_value(&caller),
        string_map(&[
            (
                "client",
                string_map(&[("id", string("billing")), ("labels", string_map(&[]))])
            ),
            ("user", string_map(&[("sub", string("alice"))])),
            ("tenant", string("acme")),
            ("scope", string("user:alice")),
        ])
    );
}

// Claims

#[test]
fn claims_keep_each_json_kind() {
    let serde_json::Value::Object(claims) = serde_json::json!({
        "absent": null,
        "admin": true,
        "level": -3,
        "big": u64::MAX,
        "ratio": 0.5,
        "sub": "alice",
        "groups": ["a", 1],
        "address": {"city": "Yerevan"},
    }) else {
        unreachable!()
    };

    assert_eq!(
        claims_value(&Claims::new(claims)),
        string_map(&[
            ("absent", Value::Null),
            ("admin", Value::Bool(true)),
            ("level", Value::Int(-3)),
            ("big", Value::UInt(u64::MAX)),
            ("ratio", Value::Float(0.5)),
            ("sub", string("alice")),
            (
                "groups",
                Value::List(Arc::new(vec![string("a"), Value::Int(1)]))
            ),
            ("address", string_map(&[("city", string("Yerevan"))])),
        ])
    );
}

#[test]
fn no_claims_are_an_empty_map() {
    assert_eq!(claims_value(&Claims::default()), string_map(&[]));
}

// Type names

#[derive(Debug, PartialEq, Eq)]
struct Token;

impl Opaque for Token {
    fn runtime_type_name(&self) -> &'static str {
        "ostrel.test.Token"
    }
}

#[test]
fn values_are_named_by_their_cel_type() {
    let names = [
        (strings(&[]), "list"),
        (string_map(&[]), "map"),
        (Value::Function(Arc::new("f".to_owned()), None), "function"),
        (Value::Int(1), "int"),
        (Value::UInt(1), "uint"),
        (Value::Float(1.0), "double"),
        (string("a"), "string"),
        (Value::Bytes(Arc::new(Vec::new())), "bytes"),
        (Value::Bool(true), "bool"),
        (Value::Duration(TimeDelta::zero()), "duration"),
        (utc(0, 0), "timestamp"),
        (Value::Opaque(Arc::new(Token)), "opaque"),
        (
            Value::Struct(Arc::new(CelStruct::new("ostrel.test.v1.Item".to_owned()))),
            "struct",
        ),
        (Value::Null, "null"),
    ];
    for (value, name) in names {
        assert_eq!(type_name(&value), name, "{value:?}");
    }
}
