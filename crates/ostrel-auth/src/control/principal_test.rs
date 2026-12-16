use super::*;

#[test]
fn every_role_is_named_as_auth_control_roles_names_it() {
    assert_eq!(
        [
            ControlRole::Viewer,
            ControlRole::Operator,
            ControlRole::Admin
        ]
        .map(ControlRole::name),
        ["viewer", "operator", "admin"]
    );
}

#[test]
fn a_role_displays_as_its_name() {
    assert_eq!(ControlRole::Operator.to_string(), "operator");
}

#[test]
fn the_roles_are_ordered_from_the_least_to_the_most_privileged() {
    assert!(ControlRole::Viewer < ControlRole::Operator);
    assert!(ControlRole::Operator < ControlRole::Admin);
    assert!(ControlRole::Admin >= ControlRole::Viewer);
    assert!(ControlRole::Viewer < ControlRole::Admin);
}

#[test]
fn a_role_holds_every_role_below_it_and_no_role_above() {
    assert_eq!(
        [
            ControlRole::Viewer,
            ControlRole::Operator,
            ControlRole::Admin
        ]
        .map(|held| ControlRole::Operator.holds(held)),
        [true, true, false]
    );
}
