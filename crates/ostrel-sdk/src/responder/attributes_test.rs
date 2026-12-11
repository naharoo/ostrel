use std::collections::BTreeMap;

use prost_types::value::Kind;

use super::*;

fn wire(kind: Kind) -> prost_types::Value {
    prost_types::Value { kind: Some(kind) }
}

fn wire_struct(fields: Vec<(&str, prost_types::Value)>) -> prost_types::Struct {
    prost_types::Struct {
        fields: fields
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect::<BTreeMap<_, _>>(),
    }
}

fn value_of(kind: Kind) -> AttributeValue {
    let attributes = Attributes::of(wire_struct(vec![("v", wire(kind))]));
    attributes
        .get("v")
        .cloned()
        .unwrap_or(AttributeValue::String("the field v is missing".to_owned()))
}

fn one_of_each() -> [AttributeValue; 6] {
    [
        AttributeValue::Null,
        AttributeValue::Bool(true),
        AttributeValue::Number(2.5),
        AttributeValue::String("billing".to_owned()),
        AttributeValue::List(vec![AttributeValue::Bool(false)]),
        AttributeValue::Map(Attributes::default()),
    ]
}

#[test]
fn a_string_value_is_read_as_text() {
    assert_eq!(
        value_of(Kind::StringValue("billing".to_owned())),
        AttributeValue::String("billing".to_owned())
    );
}

#[test]
fn a_number_value_keeps_its_fraction() {
    assert_eq!(
        value_of(Kind::NumberValue(2.5)),
        AttributeValue::Number(2.5)
    );
}

#[test]
fn a_bool_value_is_read_as_a_bool() {
    assert_eq!(
        value_of(Kind::BoolValue(false)),
        AttributeValue::Bool(false)
    );
    assert_eq!(value_of(Kind::BoolValue(true)), AttributeValue::Bool(true));
}

#[test]
fn a_null_value_is_null_whatever_its_wire_number() {
    assert_eq!(value_of(Kind::NullValue(0)), AttributeValue::Null);
    assert_eq!(value_of(Kind::NullValue(7)), AttributeValue::Null);
}

#[test]
fn a_value_without_a_kind_is_null() {
    let attributes = Attributes::of(wire_struct(vec![("v", prost_types::Value { kind: None })]));

    assert_eq!(attributes.get("v"), Some(&AttributeValue::Null));
}

#[test]
fn a_list_keeps_its_order_and_each_value_of_it_is_read_as_its_shape() {
    let list = Kind::ListValue(prost_types::ListValue {
        values: vec![
            wire(Kind::StringValue("b".to_owned())),
            wire(Kind::NumberValue(1.0)),
            wire(Kind::StringValue("a".to_owned())),
            wire(Kind::BoolValue(true)),
        ],
    });

    assert_eq!(
        value_of(list),
        AttributeValue::List(vec![
            AttributeValue::String("b".to_owned()),
            AttributeValue::Number(1.0),
            AttributeValue::String("a".to_owned()),
            AttributeValue::Bool(true),
        ])
    );
}

#[test]
fn an_empty_list_is_an_empty_list() {
    assert_eq!(
        value_of(Kind::ListValue(prost_types::ListValue { values: vec![] })),
        AttributeValue::List(vec![])
    );
}

#[test]
fn a_nested_struct_is_read_by_name_at_every_depth() {
    let inner = wire_struct(vec![("lead", wire(Kind::StringValue("alice".to_owned())))]);
    let outer = wire_struct(vec![("team", wire(Kind::StructValue(inner)))]);

    let attributes = Attributes::of(outer);

    let lead = attributes
        .get("team")
        .and_then(AttributeValue::as_map)
        .and_then(|team| team.get("lead"))
        .and_then(AttributeValue::as_str);
    assert_eq!(lead, Some("alice"));
}

#[test]
fn a_struct_inside_a_list_is_converted_too() {
    let inner = wire_struct(vec![("n", wire(Kind::NumberValue(3.0)))]);
    let list = Kind::ListValue(prost_types::ListValue {
        values: vec![wire(Kind::StructValue(inner))],
    });

    let value = value_of(list);

    let n = value
        .as_list()
        .and_then(|items| items.first())
        .and_then(AttributeValue::as_map)
        .and_then(|map| map.get("n"))
        .and_then(AttributeValue::as_number);
    assert_eq!(n, Some(3.0));
}

#[test]
fn an_empty_struct_has_no_attribute() {
    let attributes = Attributes::of(prost_types::Struct::default());

    assert!(attributes.is_empty());
    assert_eq!(attributes.len(), 0);
    assert_eq!(attributes.get("team"), None);
}

#[test]
fn a_name_that_was_not_sent_is_absent_and_a_name_that_was_is_present() {
    let attributes = Attributes::of(wire_struct(vec![(
        "team",
        wire(Kind::StringValue("billing".to_owned())),
    )]));

    assert_eq!(attributes.len(), 1);
    assert!(!attributes.is_empty());
    assert_eq!(
        attributes.get("team"),
        Some(&AttributeValue::String("billing".to_owned()))
    );
    assert_eq!(attributes.get("Team"), None);
    assert_eq!(attributes.get("other"), None);
}

#[test]
fn attributes_are_listed_by_name_in_order() {
    let attributes = Attributes::of(wire_struct(vec![
        ("zone", wire(Kind::BoolValue(true))),
        ("alpha", wire(Kind::BoolValue(false))),
        ("mid", wire(Kind::NullValue(0))),
    ]));

    let names: Vec<&str> = attributes.iter().map(|(name, _)| name).collect();

    assert_eq!(names, ["alpha", "mid", "zone"]);
}

#[test]
fn only_null_is_null() {
    let answers: Vec<bool> = one_of_each().iter().map(AttributeValue::is_null).collect();

    assert_eq!(answers, [true, false, false, false, false, false]);
}

#[test]
fn only_a_bool_reads_as_a_bool() {
    let answers: Vec<Option<bool>> = one_of_each().iter().map(AttributeValue::as_bool).collect();

    assert_eq!(answers, [None, Some(true), None, None, None, None]);
}

#[test]
fn only_a_number_reads_as_a_number() {
    let answers: Vec<Option<f64>> = one_of_each()
        .iter()
        .map(AttributeValue::as_number)
        .collect();

    assert_eq!(answers, [None, None, Some(2.5), None, None, None]);
}

#[test]
fn only_a_string_reads_as_text() {
    let values = one_of_each();
    let answers: Vec<Option<&str>> = values.iter().map(AttributeValue::as_str).collect();

    assert_eq!(answers, [None, None, None, Some("billing"), None, None]);
}

#[test]
fn only_a_list_reads_as_a_list() {
    let values = one_of_each();
    let answers: Vec<Option<&[AttributeValue]>> =
        values.iter().map(AttributeValue::as_list).collect();

    assert_eq!(
        answers,
        [
            None,
            None,
            None,
            None,
            Some([AttributeValue::Bool(false)].as_slice()),
            None
        ]
    );
}

#[test]
fn only_a_map_reads_as_a_map() {
    let values = one_of_each();
    let answers: Vec<Option<&Attributes>> = values.iter().map(AttributeValue::as_map).collect();

    assert_eq!(
        answers,
        [None, None, None, None, None, Some(&Attributes::default())]
    );
}
