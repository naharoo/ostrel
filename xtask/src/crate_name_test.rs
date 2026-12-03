use super::*;

#[test]
fn as_str_is_the_name_it_was_made_from() {
    assert_eq!(CrateName::from("ostrel-core").as_str(), "ostrel-core");
}

#[test]
fn displays_as_the_bare_name() {
    assert_eq!(CrateName::from("ostrel-core").to_string(), "ostrel-core");
}

#[test]
fn deserializes_from_a_plain_string() {
    let name: CrateName = serde_json::from_str("\"ostrel-core\"").unwrap();

    assert_eq!(name, CrateName::from("ostrel-core"));
}

#[test]
fn rejects_a_non_string() {
    let error = serde_json::from_str::<CrateName>("7").unwrap_err();

    assert_eq!(
        error.to_string(),
        "invalid type: integer `7`, expected a string at line 1 column 1"
    );
}

#[test]
fn orders_by_name_in_byte_order() {
    let mut names = [
        CrateName::from("ostrel-core"),
        CrateName::from("Ostrel"),
        CrateName::from("ostrel"),
    ];

    names.sort();

    assert_eq!(
        names.each_ref().map(CrateName::as_str),
        ["Ostrel", "ostrel", "ostrel-core"]
    );
}
