use ostrel_auth::cel::{AttributeValue, Attributes};

use super::*;

/// The name and value of a user attribute.
fn user_parts(attribute: Option<&SpanAttribute>) -> Option<(&str, &UserValue)> {
    if let Some(SpanAttribute::User(user)) = attribute {
        Some((user.name(), user.value()))
    } else {
        None
    }
}

#[test]
fn a_user_attribute_is_made_only_for_a_listed_name_the_user_has() {
    let mut user = Attributes::default();
    for (name, value) in [
        ("plan", AttributeValue::String("gold".to_owned())),
        ("access_token", AttributeValue::String("SECRET".to_owned())),
        ("unlisted", AttributeValue::Bool(true)),
        ("long", AttributeValue::String("x".repeat(10_000))),
    ] {
        user.insert(name.to_owned(), value);
    }
    let listed: Vec<String> = ["plan", "long", "absent"].map(str::to_owned).into();

    let made: Vec<Option<SpanAttribute>> = ["plan", "unlisted", "absent", "long"]
        .iter()
        .map(|name| SpanAttribute::user(name, &user, &listed))
        .collect();

    assert_eq!(
        user_parts(made[0].as_ref()),
        Some(("plan", &UserValue::Text("gold".to_owned())))
    );
    assert_eq!(made[1], None, "a name nobody listed");
    assert_eq!(made[2], None, "a name the user lacks");
    let Some((_name, UserValue::Text(cut))) = user_parts(made[3].as_ref()) else {
        panic!("{:?}", made[3]);
    };
    assert!(
        cut.ends_with(CUT_MARK) && cut.chars().count() < 10_000,
        "{cut}"
    );
}

#[test]
fn a_list_of_a_user_shows_its_first_entries_each_cut_and_a_mark_after_them() {
    let mut user = Attributes::default();
    user.insert(
        "tags".to_owned(),
        AttributeValue::StringList(
            (0..=crate::call_log::MAX_LOGGED_LIST_ENTRIES)
                .map(|n| n.to_string())
                .collect(),
        ),
    );
    let listed = vec!["tags".to_owned()];

    let made = SpanAttribute::user("tags", &user, &listed);

    let Some((_name, UserValue::Texts(shown))) = user_parts(made.as_ref()) else {
        panic!("{made:?}");
    };
    assert_eq!(shown.len(), crate::call_log::MAX_LOGGED_LIST_ENTRIES + 1);
    assert_eq!(shown.last().map(String::as_str), Some(CUT_MARK));
    assert_eq!(shown.first().map(String::as_str), Some("0"));
}
