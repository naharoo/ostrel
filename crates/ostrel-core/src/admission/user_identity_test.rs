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
    let identity = user_identity(&user())
        .expect("the user is representable")
        .expect("a user has an identity");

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

const TWO_TO_THE_53: i64 = 1 << 53;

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

fn level_of(identity: &Identity) -> Option<&Kind> {
    identity
        .attributes
        .as_ref()?
        .fields
        .get("level")?
        .kind
        .as_ref()
}

#[test]
fn an_integer_a_value_holds_exactly_reaches_the_responder_as_it_is() {
    for number in [
        TWO_TO_THE_53,
        -TWO_TO_THE_53,
        TWO_TO_THE_53 + 2,
        1 << 60,
        i64::MIN,
        0,
        -1,
    ] {
        let identity = user_identity(&user_with_level(AttributeValue::Int(number)))
            .unwrap_or_else(|refused| panic!("{number} is refused: {refused:?}"))
            .expect("a user has an identity");

        #[expect(
            clippy::cast_precision_loss,
            reason = "each of these numbers is exact as a double"
        )]
        let expected = number as f64;
        assert_eq!(
            level_of(&identity),
            Some(&Kind::NumberValue(expected)),
            "{number}"
        );
    }
}

#[test]
fn an_integer_a_value_cannot_hold_exactly_refuses_the_call_naming_the_attribute() {
    for number in [
        TWO_TO_THE_53 + 1,
        -TWO_TO_THE_53 - 1,
        (1 << 60) + 1,
        i64::MAX,
        i64::MIN + 1,
    ] {
        assert_eq!(
            user_identity(&user_with_level(AttributeValue::Int(number))),
            Err(Rejection::UserAttributeNotRepresentable {
                attribute: "level".to_owned()
            }),
            "{number}"
        );
    }
}

#[test]
fn an_attribute_that_is_not_an_integer_is_never_refused_whatever_it_looks_like() {
    for value in [
        AttributeValue::String((TWO_TO_THE_53 + 1).to_string()),
        AttributeValue::StringList(vec![(TWO_TO_THE_53 + 1).to_string()]),
        AttributeValue::Bool(true),
    ] {
        assert!(
            matches!(user_identity(&user_with_level(value.clone())), Ok(Some(_))),
            "{value:?}"
        );
    }
}

#[test]
fn of_two_attributes_that_cannot_be_held_the_first_by_name_is_the_one_named() {
    let attributes: Attributes = [
        (
            "subject".to_owned(),
            AttributeValue::String("alice".to_owned()),
        ),
        ("zeta".to_owned(), AttributeValue::Int(i64::MAX)),
        ("alpha".to_owned(), AttributeValue::Int(i64::MAX)),
    ]
    .into_iter()
    .collect();

    assert_eq!(
        user_identity(&attributes),
        Err(Rejection::UserAttributeNotRepresentable {
            attribute: "alpha".to_owned()
        })
    );
}
