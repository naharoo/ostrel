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
