use ostrel_gateway_proto::identifiers::GroupName;
use serde::Deserialize;

use crate::Location;
use crate::yaml::from_yaml_str;

#[derive(Debug, PartialEq, Deserialize)]
struct Group {
    #[serde(deserialize_with = "super::value")]
    group: GroupName,
}

#[derive(Debug, PartialEq, Deserialize)]
struct Groups {
    #[serde(deserialize_with = "super::list")]
    groups: Vec<GroupName>,
}

fn group(name: &str) -> GroupName {
    name.parse().expect("test group name is valid")
}

#[test]
fn group_name_is_read_from_a_yaml_string() {
    let read: Group = from_yaml_str("group: billing\n").expect("group name is valid");

    assert_eq!(
        read,
        Group {
            group: group("billing")
        }
    );
}

#[test]
fn invalid_group_name_is_a_parse_error_at_its_key() {
    let error = from_yaml_str::<Group>("group: Billing\n").expect_err("group name is invalid");

    assert_eq!(
        error.message(),
        "invalid value: string \"Billing\", expected a group name (group name must start with a lowercase ASCII letter or digit, found 'B')"
    );
    assert_eq!(error.location(), Some(Location { line: 1, column: 1 }));
}

#[test]
fn empty_group_name_is_a_parse_error() {
    let error = from_yaml_str::<Group>("group: \"\"\n").expect_err("group name is empty");

    assert_eq!(
        error.message(),
        "invalid value: string \"\", expected a group name (group name is empty)"
    );
}

#[test]
fn group_names_are_read_in_order() {
    let read: Groups =
        from_yaml_str("groups: [eu-west, us-east]\n").expect("group names are valid");

    assert_eq!(
        read,
        Groups {
            groups: vec![group("eu-west"), group("us-east")]
        }
    );
}

#[test]
fn invalid_group_name_in_a_list_is_a_parse_error_at_its_entry() {
    let error = from_yaml_str::<Groups>("groups:\n  - eu-west\n  - eu_west!\n")
        .expect_err("second group name is invalid");

    assert_eq!(
        error.message(),
        "invalid value: string \"eu_west!\", expected a group name (group name may contain only lowercase ASCII letters, digits, `.`, `_` and `-`, found '!' at byte 7)"
    );
    assert_eq!(error.location(), Some(Location { line: 3, column: 5 }));
}

#[test]
fn group_name_must_be_a_string_scalar() {
    let error = from_yaml_str::<Group>("group: [billing]\n").expect_err("group is a sequence");

    assert_eq!(error.message(), "expected string scalar");
    assert_eq!(error.location(), Some(Location { line: 1, column: 8 }));
}

#[derive(Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
struct OptionalGroup {
    #[serde(deserialize_with = "super::optional")]
    group: Option<GroupName>,
}

#[test]
fn optional_value_is_unset_when_absent_or_null() {
    assert_eq!(
        from_yaml_str::<OptionalGroup>("{}").ok(),
        Some(OptionalGroup::default())
    );
    assert_eq!(
        from_yaml_str::<OptionalGroup>("group: ~\n").ok(),
        Some(OptionalGroup::default())
    );
}

#[test]
fn optional_value_is_read_when_present() {
    assert_eq!(
        from_yaml_str::<OptionalGroup>("group: billing\n").ok(),
        Some(OptionalGroup {
            group: Some(group("billing"))
        })
    );
}

#[test]
fn invalid_optional_value_is_a_parse_error() {
    let error =
        from_yaml_str::<OptionalGroup>("group: -billing\n").expect_err("group name is invalid");

    assert_eq!(
        error.message(),
        "invalid value: string \"-billing\", expected a group name (group name must start with a lowercase ASCII letter or digit, found '-')"
    );
}
