use std::collections::HashMap;

use ostrel_proto::ostrel::internal::v1::policy_snapshot::GroupLimits as WireGroupLimits;

use super::*;

fn limits(default_limit: Option<u32>, per_group: &[(&str, u32)]) -> GroupLimits {
    GroupLimits::parse(Some(&WireGroupLimits {
        default_limit,
        per_group: per_group
            .iter()
            .map(|(group, limit)| ((*group).to_owned(), *limit))
            .collect::<HashMap<_, _>>(),
    }))
    .unwrap()
}

#[test]
fn a_call_whose_groups_are_not_limited_sends_nothing() {
    assert_eq!(encode(&limits(None, &[])), "");
}

#[test]
fn a_default_limit_is_d() {
    assert_eq!(encode(&limits(Some(5), &[])), r#"{"d":5}"#);
}

#[test]
fn the_limits_of_groups_are_g_in_the_order_of_the_names() {
    assert_eq!(
        encode(&limits(None, &[("green", 3), ("blue", 2)])),
        r#"{"g":{"blue":2,"green":3}}"#
    );
}

#[test]
fn a_default_and_a_group_limit_are_both_sent() {
    assert_eq!(
        encode(&limits(Some(5), &[("blue", 1)])),
        r#"{"d":5,"g":{"blue":1}}"#
    );
}
