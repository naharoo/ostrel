use std::collections::HashMap;

use super::*;

fn wire(default_limit: Option<u32>, per_group: &[(&str, u32)]) -> WireGroupLimits {
    WireGroupLimits {
        default_limit,
        per_group: per_group
            .iter()
            .map(|(name, limit)| ((*name).to_owned(), *limit))
            .collect::<HashMap<_, _>>(),
    }
}

fn group(name: &str) -> GroupName {
    GroupName::try_from(name).unwrap()
}

fn limit(number: u32) -> Option<NonZeroU32> {
    NonZeroU32::new(number)
}

#[test]
fn no_limits_at_all_limit_no_group() {
    for wire in [None, Some(wire(None, &[]))] {
        let limits = GroupLimits::parse(wire.as_ref()).unwrap();

        assert!(limits.is_unlimited());
        assert_eq!(limits.limit_of(&group("default")), None);
    }
}

#[test]
fn a_group_has_its_own_limit_else_the_default() {
    let limits = GroupLimits::parse(Some(&wire(Some(5), &[("blue", 2)]))).unwrap();

    assert_eq!(limits.limit_of(&group("blue")), limit(2));
    assert_eq!(limits.limit_of(&group("green")), limit(5));
    assert!(!limits.is_unlimited());
    assert_eq!(limits.default_limit(), limit(5));
    assert_eq!(
        limits.per_group().collect::<Vec<_>>(),
        vec![(&group("blue"), NonZeroU32::new(2).unwrap())]
    );
}

#[test]
fn a_group_limit_without_a_default_leaves_the_other_groups_unlimited() {
    let limits = GroupLimits::parse(Some(&wire(None, &[("blue", 1)]))).unwrap();

    assert_eq!(limits.limit_of(&group("blue")), limit(1));
    assert_eq!(limits.limit_of(&group("green")), None);
}

#[test]
fn a_zero_limit_is_refused_naming_where_it_is() {
    assert_eq!(
        GroupLimits::parse(Some(&wire(Some(0), &[]))),
        Err(GroupLimitsError::ZeroDefault)
    );
    assert_eq!(
        GroupLimits::parse(Some(&wire(None, &[("blue", 0)]))),
        Err(GroupLimitsError::Zero {
            group: "blue".to_owned()
        })
    );
}

#[test]
fn a_name_that_is_no_group_is_refused() {
    let error = GroupLimits::parse(Some(&wire(None, &[("Not A Group", 1)]))).unwrap_err();

    assert!(
        matches!(&error, GroupLimitsError::NotAGroup { group, .. } if group == "Not A Group"),
        "{error:?}"
    );
    assert!(
        error
            .to_string()
            .starts_with("\"Not A Group\" is not a group name")
    );
}
