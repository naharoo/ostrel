use super::*;

const OP: &str = "acme.billing.v1.Invoices/Issue";

#[test]
fn a_registrations_hash_lies_under_the_prefix_of_the_members_set() {
    assert_eq!(
        registration_key(
            "ostrel:t1:members:acme.billing.v1.Invoices/Issue",
            OP,
            "warehouse\u{1f}reg-7"
        ),
        Some("ostrel:t1:reg:reg-7".to_owned())
    );
}

#[test]
fn a_members_set_without_a_prefix_gives_the_bare_registration_key() {
    assert_eq!(
        registration_key(
            "members:acme.billing.v1.Invoices/Issue",
            OP,
            "north\u{1f}reg-1"
        ),
        Some("reg:reg-1".to_owned())
    );
}

#[test]
fn an_entry_without_a_registration_id_names_no_registration() {
    assert_eq!(
        registration_key("p:members:acme.billing.v1.Invoices/Issue", OP, "north"),
        None
    );
}

#[test]
fn a_key_of_another_set_names_no_registration() {
    assert_eq!(
        registration_key(
            "p:members:acme.orders.v1.Orders/Create",
            OP,
            "north\u{1f}reg-1"
        ),
        None
    );
}

#[test]
fn credits_are_read_from_what_hget_printed() {
    assert_eq!(parse_credits("3\n"), Some(3));
    assert_eq!(parse_credits("0\n"), Some(0));
    assert_eq!(parse_credits("12"), Some(12));
}

#[test]
fn a_registration_that_is_gone_prints_nothing_and_has_no_credits() {
    assert_eq!(parse_credits(""), None);
    assert_eq!(parse_credits("\n"), None);
}

#[test]
fn something_that_is_not_a_number_has_no_credits() {
    assert_eq!(parse_credits("(nil)\n"), None);
}

#[test]
fn a_credit_advertised_by_any_registration_counts() {
    assert!(advertise_credit(&[0, 1]));
    assert!(advertise_credit(&[4]));
}

#[test]
fn no_registration_and_registrations_without_credit_advertise_none() {
    assert!(!advertise_credit(&[]));
    assert!(!advertise_credit(&[0]));
    assert!(!advertise_credit(&[0, 0]));
}

#[test]
fn the_registrations_that_advertise_a_credit_are_counted() {
    assert_eq!(count_advertising(&[1, 0, 3]), 2);
    assert_eq!(count_advertising(&[1, 1]), 2);
}

#[test]
fn registrations_without_credit_and_no_registration_count_none() {
    assert_eq!(count_advertising(&[0, 0]), 0);
    assert_eq!(count_advertising(&[]), 0);
}
