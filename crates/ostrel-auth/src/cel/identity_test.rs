use super::*;

fn text(value: &str) -> AttributeValue {
    AttributeValue::String(value.to_owned())
}

#[test]
fn default_attributes_are_empty() {
    let attributes = Attributes::default();

    assert_eq!(attributes.get("tenant"), None);
    assert_eq!(attributes.iter().count(), 0);
}

#[test]
fn inserted_attribute_is_found_by_name() {
    let mut attributes = Attributes::default();

    attributes.insert("tenant".to_owned(), text("acme"));

    assert_eq!(attributes.get("tenant"), Some(&text("acme")));
    assert_eq!(attributes.get("Tenant"), None);
}

#[test]
fn inserting_an_existing_name_replaces_its_value() {
    let mut attributes = Attributes::default();
    attributes.insert("level".to_owned(), AttributeValue::Int(1));

    attributes.insert("level".to_owned(), AttributeValue::Bool(true));

    assert_eq!(attributes.get("level"), Some(&AttributeValue::Bool(true)));
    assert_eq!(attributes.iter().count(), 1);
}

#[test]
fn attributes_iterate_in_name_order() {
    let attributes: Attributes = [
        ("b".to_owned(), AttributeValue::Int(2)),
        ("a".to_owned(), AttributeValue::Int(1)),
        (
            "c".to_owned(),
            AttributeValue::StringList(vec!["x".to_owned()]),
        ),
    ]
    .into_iter()
    .collect();

    let names: Vec<&str> = attributes.iter().map(|(name, _)| name.as_str()).collect();
    let borrowed: Vec<&str> = (&attributes)
        .into_iter()
        .map(|(name, _)| name.as_str())
        .collect();

    assert_eq!(names, ["a", "b", "c"]);
    assert_eq!(borrowed, names);
}

#[test]
fn collecting_a_repeated_name_keeps_the_last_value() {
    let attributes: Attributes = [
        ("tenant".to_owned(), text("first")),
        ("tenant".to_owned(), text("last")),
    ]
    .into_iter()
    .collect();

    assert_eq!(attributes.get("tenant"), Some(&text("last")));
}

#[test]
fn claims_expose_the_claim_set() {
    let mut set = serde_json::Map::new();
    set.insert("sub".to_owned(), serde_json::json!("alice"));

    let claims = Claims::new(set.clone());

    assert_eq!(claims.as_map(), &set);
    assert!(Claims::default().as_map().is_empty());
}
