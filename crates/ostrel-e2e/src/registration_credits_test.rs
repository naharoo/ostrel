use super::*;

const OP: &str = "acme.billing.v1.Invoices/Issue";

#[test]
fn an_entry_of_the_members_set_names_its_registration_after_its_group() {
    assert_eq!(registration_id("warehouse\u{1f}reg-7"), Some("reg-7"));
    assert_eq!(registration_id("warehouse"), None);
}

#[test]
fn an_entry_of_the_members_set_names_its_group_before_its_registration() {
    assert_eq!(
        registration_group("warehouse\u{1f}reg-7"),
        Some("warehouse")
    );
    assert_eq!(registration_group("warehouse"), None);
}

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
    assert_eq!(parse_number("3\n"), Some(3));
    assert_eq!(parse_number("0\n"), Some(0));
    assert_eq!(parse_number("12"), Some(12));
}

#[test]
fn a_registration_that_is_gone_prints_nothing_and_has_no_credits() {
    assert_eq!(parse_number(""), None);
    assert_eq!(parse_number("\n"), None);
}

#[test]
fn something_that_is_not_a_number_has_no_credits() {
    assert_eq!(parse_number("(nil)\n"), None);
}

fn live(credits: u64) -> Registration {
    Registration {
        credits,
        expires_at: 2_000,
    }
}

fn lapsed(credits: u64) -> Registration {
    Registration {
        credits,
        expires_at: 1_000,
    }
}

#[test]
fn a_registration_is_live_until_the_instant_its_lease_ends() {
    assert!(live(0).is_live_at(1_999));
    assert!(!live(0).is_live_at(2_000), "the lease ends at its instant");
    assert!(!live(0).is_live_at(2_001));
}

#[test]
fn the_registrations_that_advertise_a_credit_are_counted() {
    assert_eq!(count_advertising(&[live(1), live(0), live(3)], 1_500), 2);
    assert_eq!(count_advertising(&[live(1), live(1)], 1_500), 2);
}

#[test]
fn registrations_without_credit_and_no_registration_count_none() {
    assert_eq!(count_advertising(&[live(0), live(0)], 1_500), 0);
    assert_eq!(count_advertising(&[], 1_500), 0);
}

#[test]
fn a_lapsed_registration_advertises_nothing() {
    assert_eq!(count_advertising(&[lapsed(5), live(0)], 1_500), 0);
    assert_eq!(count_advertising(&[lapsed(5), live(2)], 1_500), 1);
}

#[test]
fn the_wait_is_over_once_the_registrations_are_listed_and_one_advertises_a_credit() {
    assert!(served(&[live(0), live(1)], 2, 1_500));
    assert!(served(&[live(1)], 1, 1_500));
    assert!(served(&[live(2), live(0), live(1)], 2, 1_500));
}

#[test]
fn the_wait_goes_on_while_a_registration_is_not_listed_or_none_advertises_a_credit() {
    assert!(
        !served(&[live(1)], 2, 1_500),
        "the second registration is not listed yet"
    );
    assert!(
        !served(&[live(0), live(0)], 2, 1_500),
        "both are listed and neither advertises"
    );
    assert!(!served(&[], 1, 1_500));
}

#[test]
fn a_lapsed_registration_is_not_one_of_the_listed() {
    assert!(
        !served(&[lapsed(1), live(1)], 2, 1_500),
        "only one registration is live"
    );
    assert!(
        !served(&[lapsed(1), live(0)], 1, 1_500),
        "the only credit is advertised by a lapsed registration"
    );
    assert!(served(&[lapsed(0), live(1)], 1, 1_500));
}

#[test]
fn the_leases_are_renewed_once_every_listed_registration_ends_at_or_after_the_floor() {
    let ending = |expires_at| Registration {
        credits: 0,
        expires_at,
    };
    assert!(renewed(&[ending(5_000), ending(5_001)], 5_000, 2));
    assert!(!renewed(&[ending(5_000), ending(4_999)], 5_000, 2));
    assert!(!renewed(&[ending(5_000)], 5_000, 2), "one is not listed");
    assert!(!renewed(&[], 5_000, 1));
    assert!(renewed(&[], 5_000, 0));
}

fn sessions(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

#[test]
fn a_session_that_held_a_registration_before_is_not_new() {
    assert_eq!(
        new_sessions(&sessions(&["a", "b"]), &sessions(&["b", "a"])),
        Vec::<String>::new()
    );
}

#[test]
fn a_session_that_held_a_registration_before_and_no_longer_does_is_not_new() {
    assert_eq!(
        new_sessions(&sessions(&["a", "b"]), &sessions(&["b"])),
        Vec::<String>::new()
    );
}

#[test]
fn the_sessions_that_hold_a_registration_only_now_are_new_in_order() {
    assert_eq!(
        new_sessions(&sessions(&["b"]), &sessions(&["z", "b", "c"])),
        vec!["c".to_owned(), "z".to_owned()]
    );
    assert_eq!(
        new_sessions(&sessions(&[]), &sessions(&["a"])),
        vec!["a".to_owned()]
    );
}
