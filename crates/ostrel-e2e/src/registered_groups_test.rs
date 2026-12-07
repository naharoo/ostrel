use super::*;

fn entries(raw: &[&str]) -> Vec<String> {
    raw.iter().map(|entry| (*entry).to_owned()).collect()
}

#[test]
fn a_group_is_named_once_however_many_registrations_it_holds() {
    assert_eq!(
        group_names(&entries(&[
            "south\u{1f}reg-2",
            "north\u{1f}reg-1",
            "south\u{1f}reg-3"
        ])),
        ["north", "south"]
    );
}

#[test]
fn an_entry_without_a_registration_id_names_no_group() {
    assert_eq!(group_names(&entries(&["north"])), Vec::<String>::new());
}

#[test]
fn no_entry_names_no_group() {
    assert_eq!(group_names(&[]), Vec::<String>::new());
}
