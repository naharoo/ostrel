use ostrel_auth::cel::{AttributeValue, Attributes};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttributeValue as WireValue, StringList, attribute_value::Kind,
};

use super::*;

fn user() -> Attributes {
    [
        (
            "subject".to_owned(),
            AttributeValue::String("alice".to_owned()),
        ),
        (
            "issuer".to_owned(),
            AttributeValue::String("https://idp".to_owned()),
        ),
        (
            "groups".to_owned(),
            AttributeValue::StringList(vec!["a".to_owned(), "b".to_owned()]),
        ),
        ("admin".to_owned(), AttributeValue::Bool(true)),
        ("level".to_owned(), AttributeValue::Int(3)),
    ]
    .into_iter()
    .collect()
}

fn wire(kind: Kind) -> WireValue {
    WireValue { kind: Some(kind) }
}

#[test]
fn a_user_is_keyed_by_its_subject_and_its_issuer() {
    let attributes = user();
    let key = UserKey::of(&attributes);

    assert_eq!((key.subject, key.issuer), ("alice", "https://idp"));
}

#[test]
fn no_user_has_an_empty_key_and_no_identity() {
    let nobody = Attributes::default();
    let key = UserKey::of(&nobody);

    assert_eq!((key.subject, key.issuer), ("", ""));
    assert_eq!(user_identity(&nobody), None);
}

#[test]
fn an_identity_names_the_subject_and_carries_every_attribute_with_its_type() {
    let identity = user_identity(&user()).expect("a user has an identity");

    assert_eq!(identity.id, "alice");
    let mut fields: Vec<(String, WireValue)> = identity.attributes.into_iter().collect();
    fields.sort_by(|left, right| left.0.cmp(&right.0));
    assert_eq!(
        fields,
        vec![
            ("admin".to_owned(), wire(Kind::BoolValue(true))),
            (
                "groups".to_owned(),
                wire(Kind::StringListValue(StringList {
                    values: vec!["a".to_owned(), "b".to_owned()]
                }))
            ),
            (
                "issuer".to_owned(),
                wire(Kind::StringValue("https://idp".to_owned()))
            ),
            ("level".to_owned(), wire(Kind::IntValue(3))),
            (
                "subject".to_owned(),
                wire(Kind::StringValue("alice".to_owned()))
            ),
        ]
    );
}

#[test]
fn a_user_without_a_subject_has_no_identity() {
    let attributes: Attributes = [("level".to_owned(), AttributeValue::Int(3))]
        .into_iter()
        .collect();

    assert_eq!(user_identity(&attributes), None);
}

fn user_with_level(level: AttributeValue) -> Attributes {
    [
        (
            "subject".to_owned(),
            AttributeValue::String("alice".to_owned()),
        ),
        ("level".to_owned(), level),
    ]
    .into_iter()
    .collect()
}

#[test]
fn an_integer_reaches_the_responder_exactly_whatever_its_size() {
    for number in [
        i64::MAX,
        i64::MIN,
        i64::MIN + 1,
        (1 << 53) + 1,
        -(1 << 53) - 1,
        (1 << 60) + 1,
        1 << 53,
        0,
        -1,
    ] {
        let identity =
            user_identity(&user_with_level(AttributeValue::Int(number))).expect("an identity");

        assert_eq!(
            identity.attributes.get("level"),
            Some(&wire(Kind::IntValue(number))),
            "{number}"
        );
    }
}

#[test]
fn a_string_that_looks_like_a_number_stays_a_string() {
    let digits = ((1_i64 << 53) + 1).to_string();

    let identity = user_identity(&user_with_level(AttributeValue::String(digits.clone())))
        .expect("an identity");

    assert_eq!(
        identity.attributes.get("level"),
        Some(&wire(Kind::StringValue(digits)))
    );
}
