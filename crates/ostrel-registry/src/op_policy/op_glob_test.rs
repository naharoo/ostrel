use super::*;

fn op(text: &str) -> OpId {
    text.parse().expect("test OpId is valid")
}

fn glob(text: &str) -> OpGlob {
    text.parse().expect("test glob is valid")
}

#[test]
fn glob_without_wildcard_matches_only_the_same_op() {
    let exact = glob("acme.orders.v1.Orders/Create");

    assert!(exact.matches(&op("acme.orders.v1.Orders/Create")));
    assert!(!exact.matches(&op("acme.orders.v1.Orders/Cancel")));
    assert!(!exact.matches(&op("acme.orders.v1.Orders/CreateMany")));
}

#[test]
fn trailing_wildcard_matches_every_op_of_a_package() {
    let package = glob("acme.orders.v1.*");

    assert!(package.matches(&op("acme.orders.v1.Orders/Create")));
    assert!(package.matches(&op("acme.orders.v1.Billing/Charge")));
    assert!(!package.matches(&op("acme.orders.v2.Orders/Create")));
}

#[test]
fn wildcard_matches_across_dots_and_the_method_separator() {
    let prefix = glob("acme.*");

    assert!(prefix.matches(&op("acme.orders.v1.Orders/Create")));
    assert!(prefix.matches(&op("acme.billing.v3.Invoices/Send")));
    assert!(!prefix.matches(&op("other.acme.v1.Orders/Create")));
}

#[test]
fn lone_wildcard_matches_every_op() {
    assert!(glob("*").matches(&op("acme.orders.v1.Orders/Create")));
}

#[test]
fn wildcard_matches_an_empty_run() {
    assert!(glob("acme.orders.v1.Orders/Create*").matches(&op("acme.orders.v1.Orders/Create")));
}

#[test]
fn wildcards_in_the_middle_match_any_service_or_method() {
    let any_create = glob("acme.*.v1.*/Create");

    assert!(any_create.matches(&op("acme.orders.v1.Orders/Create")));
    assert!(any_create.matches(&op("acme.billing.v1.Invoices/Create")));
    assert!(!any_create.matches(&op("acme.orders.v1.Orders/Cancel")));
    assert!(!any_create.matches(&op("acme.orders.v2.Orders/Create")));
}

#[test]
fn glob_matching_is_case_sensitive() {
    assert!(!glob("acme.orders.v1.orders/*").matches(&op("acme.orders.v1.Orders/Create")));
}

#[test]
fn glob_displays_its_text() {
    assert_eq!(glob("acme.*").to_string(), "acme.*");
}

#[test]
fn empty_glob_is_rejected() {
    assert_eq!("".parse::<OpGlob>(), Err(OpGlobError::Empty));
}

#[test]
fn glob_with_a_character_no_op_id_can_contain_is_rejected() {
    assert_eq!(
        "acme.orders.v1.?".parse::<OpGlob>(),
        Err(OpGlobError::InvalidCharacter {
            character: '?',
            position: 15,
        })
    );
    assert_eq!(
        "acme orders".parse::<OpGlob>(),
        Err(OpGlobError::InvalidCharacter {
            character: ' ',
            position: 4,
        })
    );
    assert_eq!(
        "acme.[ab].v1.*".parse::<OpGlob>(),
        Err(OpGlobError::InvalidCharacter {
            character: '[',
            position: 5,
        })
    );
}
