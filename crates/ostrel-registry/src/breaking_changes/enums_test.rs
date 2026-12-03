use super::*;
use crate::breaking_changes::test_support::path;
use crate::breaking_changes::{BreakingChange, BreakingChangeKind};
use crate::contract_descriptor::test_support::orders_pool;

const STATE: &str = "acme.orders.v1.State";

/// The changes of enum `State` from the `old` to the `new` file body.
fn state_changes(old: &str, new: &str) -> Vec<BreakingChange> {
    let old_pool = orders_pool(old);
    let new_pool = orders_pool(new);
    enum_changes(
        &old_pool.get_enum_by_name(STATE).unwrap(),
        new_pool.get_enum_by_name(STATE).as_ref(),
    )
}

fn change(at: &str, kind: BreakingChangeKind) -> BreakingChange {
    BreakingChange {
        path: path(at),
        kind,
    }
}

#[test]
fn unchanged_enum_has_no_changes() {
    let body =
        "enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 1; reserved 5; reserved \"STATE_OLD\"; }";

    assert_eq!(state_changes(body, body), Vec::new());
}

#[test]
fn deleted_enum_is_enum_deleted() {
    let old_pool = orders_pool("enum State { STATE_UNSPECIFIED = 0; }");

    assert_eq!(
        enum_changes(&old_pool.get_enum_by_name(STATE).unwrap(), None),
        vec![change(STATE, BreakingChangeKind::EnumDeleted)]
    );
}

#[test]
fn added_value_is_allowed() {
    assert_eq!(
        state_changes(
            "enum State { STATE_UNSPECIFIED = 0; }",
            "enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 1; }"
        ),
        Vec::new()
    );
}

#[test]
fn deleted_value_without_reservation_is_enum_value_deleted() {
    assert_eq!(
        state_changes(
            "enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 1; }",
            "enum State { STATE_UNSPECIFIED = 0; }"
        ),
        vec![change(
            "acme.orders.v1.State.STATE_OPEN",
            BreakingChangeKind::EnumValueDeleted { number: 1 }
        )]
    );
}

#[test]
fn deleted_value_with_number_and_name_reserved_is_allowed() {
    assert_eq!(
        state_changes(
            "enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 1; }",
            "enum State { STATE_UNSPECIFIED = 0; reserved 1; reserved \"STATE_OPEN\"; }"
        ),
        Vec::new()
    );
}

#[test]
fn deleted_value_with_its_number_in_a_reserved_range_and_its_name_reserved_is_allowed() {
    assert_eq!(
        state_changes(
            "enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 3; }",
            "enum State { STATE_UNSPECIFIED = 0; reserved 2 to 4; reserved \"STATE_OPEN\"; }"
        ),
        Vec::new()
    );
}

#[test]
fn deleted_value_with_only_its_number_reserved_is_enum_value_deleted() {
    assert_eq!(
        state_changes(
            "enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 1; }",
            "enum State { STATE_UNSPECIFIED = 0; reserved 1; }"
        ),
        vec![change(
            "acme.orders.v1.State.STATE_OPEN",
            BreakingChangeKind::EnumValueDeleted { number: 1 }
        )]
    );
}

#[test]
fn deleted_value_with_only_its_name_reserved_is_enum_value_deleted() {
    assert_eq!(
        state_changes(
            "enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 1; }",
            "enum State { STATE_UNSPECIFIED = 0; reserved \"STATE_OPEN\"; }"
        ),
        vec![change(
            "acme.orders.v1.State.STATE_OPEN",
            BreakingChangeKind::EnumValueDeleted { number: 1 }
        )]
    );
}

#[test]
fn deleted_value_with_its_number_just_outside_a_reserved_range_is_enum_value_deleted() {
    assert_eq!(
        state_changes(
            "enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 5; }",
            "enum State { STATE_UNSPECIFIED = 0; reserved 2 to 4; reserved \"STATE_OPEN\"; }"
        ),
        vec![change(
            "acme.orders.v1.State.STATE_OPEN",
            BreakingChangeKind::EnumValueDeleted { number: 5 }
        )]
    );
}

#[test]
fn renamed_value_is_enum_value_changed() {
    assert_eq!(
        state_changes(
            "enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 1; }",
            "enum State { STATE_UNSPECIFIED = 0; STATE_ACTIVE = 1; }"
        ),
        vec![change(
            "acme.orders.v1.State.STATE_ACTIVE",
            BreakingChangeKind::EnumValueChanged {
                number: 1,
                old_name: "STATE_OPEN".to_owned(),
                new_name: "STATE_ACTIVE".to_owned(),
            }
        )]
    );
}

#[test]
fn adding_an_alias_for_an_existing_number_is_allowed() {
    assert_eq!(
        state_changes(
            "enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 1; }",
            "enum State { option allow_alias = true; STATE_UNSPECIFIED = 0; STATE_OPEN = 1; STATE_ACTIVE = 1; }"
        ),
        Vec::new()
    );
}

#[test]
fn renumbered_value_is_enum_value_deleted() {
    assert_eq!(
        state_changes(
            "enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 1; }",
            "enum State { STATE_UNSPECIFIED = 0; STATE_OPEN = 2; }"
        ),
        vec![change(
            "acme.orders.v1.State.STATE_OPEN",
            BreakingChangeKind::EnumValueDeleted { number: 1 }
        )]
    );
}

#[test]
fn negative_value_numbers_are_compared_like_any_other() {
    assert_eq!(
        state_changes(
            "enum State { STATE_UNSPECIFIED = 0; STATE_BACK = -1; }",
            "enum State { STATE_UNSPECIFIED = 0; STATE_REVERSE = -1; }"
        ),
        vec![change(
            "acme.orders.v1.State.STATE_REVERSE",
            BreakingChangeKind::EnumValueChanged {
                number: -1,
                old_name: "STATE_BACK".to_owned(),
                new_name: "STATE_REVERSE".to_owned(),
            }
        )]
    );
}
