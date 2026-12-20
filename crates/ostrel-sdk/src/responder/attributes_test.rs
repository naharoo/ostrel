use std::collections::HashMap;

use ostrel_gateway_proto::ostrel::gateway::v1::attribute_value::Kind;
use ostrel_gateway_proto::ostrel::gateway::v1::{AttributeValue as Wire, StringList};

use super::*;

fn wire(kind: Kind) -> Wire {
    Wire { kind: Some(kind) }
}

fn attributes_of(fields: Vec<(&str, Wire)>) -> Attributes {
    Attributes::of(
        fields
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect::<HashMap<_, _>>(),
    )
}

fn value_of(kind: Kind) -> AttributeValue {
    attributes_of(vec![("v", wire(kind))])
        .get("v")
        .cloned()
        .unwrap_or(AttributeValue::String("the field v is missing".to_owned()))
}

fn one_of_each() -> [AttributeValue; 4] {
    [
        AttributeValue::Bool(true),
        AttributeValue::Int(7),
        AttributeValue::String("billing".to_owned()),
        AttributeValue::StringList(vec!["a".to_owned()]),
    ]
}

#[test]
fn each_kind_the_node_sends_is_read_as_its_own_type() {
    assert_eq!(
        value_of(Kind::StringValue("billing".to_owned())),
        AttributeValue::String("billing".to_owned())
    );
    assert_eq!(
        value_of(Kind::BoolValue(false)),
        AttributeValue::Bool(false)
    );
    assert_eq!(value_of(Kind::IntValue(-3)), AttributeValue::Int(-3));
    assert_eq!(
        value_of(Kind::StringListValue(StringList {
            values: vec!["b".to_owned(), "a".to_owned()]
        })),
        AttributeValue::StringList(vec!["b".to_owned(), "a".to_owned()])
    );
}

#[test]
fn a_64_bit_integer_is_read_exactly_at_the_extremes_and_beyond_a_double() {
    for number in [i64::MAX, i64::MIN, (1 << 53) + 1, -(1 << 53) - 1] {
        assert_eq!(
            value_of(Kind::IntValue(number)).as_int(),
            Some(number),
            "{number}"
        );
    }
}

#[test]
fn a_value_without_a_kind_is_left_out() {
    let attributes = attributes_of(vec![
        ("empty", Wire { kind: None }),
        ("team", wire(Kind::StringValue("billing".to_owned()))),
    ]);

    assert_eq!(attributes.get("empty"), None);
    assert_eq!(attributes.len(), 1);
}

#[test]
fn a_name_that_was_not_sent_is_absent_and_a_name_that_was_is_present() {
    let attributes = attributes_of(vec![(
        "team",
        wire(Kind::StringValue("billing".to_owned())),
    )]);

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
    let attributes = attributes_of(vec![
        ("zone", wire(Kind::BoolValue(true))),
        ("alpha", wire(Kind::BoolValue(false))),
        ("mid", wire(Kind::IntValue(1))),
    ]);

    let names: Vec<&str> = attributes.iter().map(|(name, _)| name).collect();

    assert_eq!(names, ["alpha", "mid", "zone"]);
}

#[test]
fn only_a_bool_reads_as_a_bool() {
    let answers: Vec<Option<bool>> = one_of_each().iter().map(AttributeValue::as_bool).collect();

    assert_eq!(answers, [Some(true), None, None, None]);
}

#[test]
fn only_an_integer_reads_as_an_integer() {
    let answers: Vec<Option<i64>> = one_of_each().iter().map(AttributeValue::as_int).collect();

    assert_eq!(answers, [None, Some(7), None, None]);
}

#[test]
fn only_text_reads_as_text() {
    let values = one_of_each();
    let answers: Vec<Option<&str>> = values.iter().map(AttributeValue::as_str).collect();

    assert_eq!(answers, [None, None, Some("billing"), None]);
}

#[test]
fn only_a_list_of_text_reads_as_a_list_of_text() {
    let values = one_of_each();
    let answers: Vec<Option<&[String]>> =
        values.iter().map(AttributeValue::as_string_list).collect();

    assert_eq!(
        answers,
        [None, None, None, Some(["a".to_owned()].as_slice())]
    );
}
