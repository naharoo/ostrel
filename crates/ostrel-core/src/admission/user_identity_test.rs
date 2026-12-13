use ostrel_auth::cel::{AttributeValue, Attributes};
use prost_types::value::Kind;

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

fn string(text: &str) -> Value {
    Value {
        kind: Some(Kind::StringValue(text.to_owned())),
    }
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
    assert_eq!(user_identity(&nobody), Ok(None));
}

#[test]
fn an_identity_names_the_subject_and_carries_every_attribute() {
    let identity = user_identity(&user()).expect("the user is representable").expect("a user has an identity");

    assert_eq!(identity.id, "alice");
    let mut fields: Vec<(String, Value)> = identity
        .attributes
        .expect("attributes")
        .fields
        .into_iter()
        .collect();
    fields.sort_by(|left, right| left.0.cmp(&right.0));
    assert_eq!(
        fields,
        vec![
            (
                "admin".to_owned(),
                Value {
                    kind: Some(Kind::BoolValue(true))
                }
            ),
            (
                "groups".to_owned(),
                Value {
                    kind: Some(Kind::ListValue(ListValue {
                        values: vec![string("a"), string("b")]
                    }))
                }
            ),
            ("issuer".to_owned(), string("https://idp")),
            (
                "level".to_owned(),
                Value {
                    kind: Some(Kind::NumberValue(3.0))
                }
            ),
            ("subject".to_owned(), string("alice")),
        ]
    );
}

#[test]
fn a_user_without_a_subject_has_no_identity() {
    let attributes: Attributes = [("level".to_owned(), AttributeValue::Int(3))]
        .into_iter()
        .collect();

    assert_eq!(user_identity(&attributes), Ok(None));
}
