use std::time::Duration;

use super::*;
use crate::cel::{AttributeValue, Attributes};
use crate::test_support::at;

const NOW: u64 = 1_800_000_000;
const TTL: Duration = Duration::from_hours(8);

fn secret(byte: u8) -> Vec<u8> {
    vec![byte; SessionKey::MIN_SECRET_BYTES]
}

fn key(byte: u8) -> SessionKey {
    SessionKey::from_secret(&secret(byte)).unwrap()
}

fn attributes() -> Attributes {
    [
        ("subject", AttributeValue::String("ann".to_owned())),
        (
            "groups",
            AttributeValue::StringList(vec!["ostrel-operators".to_owned(), "dev".to_owned()]),
        ),
        ("verified", AttributeValue::Bool(true)),
        ("level", AttributeValue::Int(-3)),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect()
}

fn session(key: &SessionKey) -> Session {
    key.begin("ann", "https://login.acme.com", attributes(), at(NOW), TTL)
        .unwrap()
}

/// The cookie value with its last character changed to another that is also valid base64url.
fn corrupted(cookie: &str) -> String {
    let (head, last) = cookie.split_at(cookie.len() - 1);
    let other = if last == "A" { "B" } else { "A" };
    format!("{head}{other}")
}

#[test]
fn a_secret_of_the_minimum_length_is_a_key_and_a_shorter_one_is_refused() {
    assert!(SessionKey::from_secret(&secret(1)).is_ok());

    let short = vec![1; SessionKey::MIN_SECRET_BYTES - 1];
    assert_eq!(
        SessionKey::from_secret(&short).err(),
        Some(SessionKeyError::TooShort {
            length: SessionKey::MIN_SECRET_BYTES - 1,
            minimum: SessionKey::MIN_SECRET_BYTES,
        })
    );
}

#[test]
fn a_session_opens_to_what_was_sealed() {
    let key = key(1);
    let sealed = session(&key);

    let opened = key.open(&key.seal(&sealed).unwrap(), at(NOW + 1)).unwrap();

    assert_eq!(opened, sealed);
    assert_eq!(opened.subject, "ann");
    assert_eq!(opened.issuer, "https://login.acme.com");
    assert_eq!(opened.attributes, attributes());
    assert_eq!(opened.started, at(NOW));
    assert_eq!(opened.ends, at(NOW) + TTL);
}

#[test]
fn two_seals_of_one_session_differ_and_both_open() {
    let key = key(1);
    let session = session(&key);

    let first = key.seal(&session).unwrap();
    let second = key.seal(&session).unwrap();

    assert_ne!(first, second);
    assert_eq!(key.open(&first, at(NOW)).unwrap(), session);
    assert_eq!(key.open(&second, at(NOW)).unwrap(), session);
}

#[test]
fn a_session_is_open_one_second_before_its_end_and_expired_at_it() {
    let key = key(1);
    let cookie = key.seal(&session(&key)).unwrap();
    let end = NOW + TTL.as_secs();

    assert!(key.open(&cookie, at(end - 1)).is_ok());
    assert_eq!(key.open(&cookie, at(end)), Err(SessionError::Expired));
    assert_eq!(key.open(&cookie, at(end + 1)), Err(SessionError::Expired));
}

#[test]
fn a_cookie_sealed_under_another_key_is_refused() {
    let cookie = key(1).seal(&session(&key(1))).unwrap();

    assert_eq!(key(2).open(&cookie, at(NOW)), Err(SessionError::Tampered));
}

#[test]
fn a_cookie_with_a_changed_character_is_refused() {
    let key = key(1);
    let cookie = key.seal(&session(&key)).unwrap();

    assert_eq!(
        key.open(&corrupted(&cookie), at(NOW)),
        Err(SessionError::Tampered)
    );
}

#[test]
fn a_cookie_with_a_changed_character_in_the_middle_is_refused() {
    let key = key(1);
    let cookie = key.seal(&session(&key)).unwrap();
    let middle = cookie.len() / 2;
    let mut bytes = cookie.into_bytes();
    bytes[middle] = if bytes[middle] == b'A' { b'B' } else { b'A' };

    assert_eq!(
        key.open(&String::from_utf8(bytes).unwrap(), at(NOW)),
        Err(SessionError::Tampered)
    );
}

#[test]
fn a_cookie_that_is_not_base64_is_malformed() {
    assert_eq!(
        key(1).open("not base64 !!", at(NOW)),
        Err(SessionError::Malformed)
    );
}

#[test]
fn a_cookie_shorter_than_a_nonce_and_a_tag_is_malformed() {
    assert_eq!(key(1).open("AAAA", at(NOW)), Err(SessionError::Malformed));
    assert_eq!(key(1).open("", at(NOW)), Err(SessionError::Malformed));
}

#[test]
fn a_session_whose_cookie_would_pass_four_kibibytes_is_not_sealed() {
    let key = key(1);
    let mut big = attributes();
    big.insert(
        "groups".to_owned(),
        AttributeValue::StringList(vec!["g".repeat(4000)]),
    );
    let session = key
        .begin("ann", "https://login.acme.com", big, at(NOW), TTL)
        .unwrap();

    let Err(SessionError::TooLarge { length, maximum }) = key.seal(&session) else {
        panic!("the session was sealed");
    };

    assert_eq!(maximum, SessionKey::MAX_COOKIE_BYTES);
    assert!(length > maximum, "{length}");
}

#[test]
fn a_session_whose_cookie_is_exactly_four_kibibytes_is_sealed() {
    let key = key(1);
    let sealed_with = |padding: usize| {
        let mut attributes = attributes();
        attributes.insert(
            "pad".to_owned(),
            AttributeValue::String("x".repeat(padding)),
        );
        let session = key
            .begin("ann", "https://login.acme.com", attributes, at(NOW), TTL)
            .unwrap();
        key.seal(&session)
    };
    let mut padding = 2000;
    while sealed_with(padding).is_ok() {
        padding += 1;
    }

    let largest = sealed_with(padding - 1).unwrap();
    let Err(SessionError::TooLarge { length, .. }) = sealed_with(padding) else {
        panic!("one more byte was sealed");
    };

    assert!(largest.len() <= SessionKey::MAX_COOKIE_BYTES);
    assert!(
        length > SessionKey::MAX_COOKIE_BYTES,
        "one byte more is {length}, not over the maximum"
    );
    assert!(
        SessionKey::MAX_COOKIE_BYTES - largest.len() < 4,
        "the largest cookie that is sealed is {}, more than a base64 group under the maximum",
        largest.len()
    );
}

#[test]
fn a_pending_login_cannot_be_opened_as_a_session_nor_a_session_as_a_pending_login() {
    let key = key(1);
    let pending = PendingLogin {
        state: "s".to_owned(),
        nonce: "n".to_owned(),
        verifier: "v".to_owned(),
        return_to: "/ui/calls".to_owned(),
        expires: at(NOW + 600),
    };

    let pending_cookie = key.seal_pending(&pending).unwrap();
    let session_cookie = key.seal(&session(&key)).unwrap();

    assert_eq!(
        key.open(&pending_cookie, at(NOW)),
        Err(SessionError::Tampered)
    );
    assert_eq!(
        key.open_pending(&session_cookie, at(NOW)),
        Err(SessionError::Tampered)
    );
}

#[test]
fn a_pending_login_opens_to_what_was_sealed_until_it_expires() {
    let key = key(1);
    let pending = PendingLogin {
        state: "s".to_owned(),
        nonce: "n".to_owned(),
        verifier: "v".to_owned(),
        return_to: "/ui/calls".to_owned(),
        expires: at(NOW + 600),
    };
    let cookie = key.seal_pending(&pending).unwrap();

    assert_eq!(key.open_pending(&cookie, at(NOW + 599)), Ok(pending));
    assert_eq!(
        key.open_pending(&cookie, at(NOW + 600)),
        Err(SessionError::Expired)
    );
}

#[test]
fn a_session_has_a_csrf_token_that_its_own_session_accepts() {
    let key = key(1);
    let session = session(&key);

    assert!(key.csrf_matches(&session, &key.csrf_token(&session)));
}

#[test]
fn the_csrf_token_of_a_session_is_the_same_each_time_and_not_that_of_another_session() {
    let key = key(1);
    let first = session(&key);
    let second = session(&key);

    assert_eq!(key.csrf_token(&first), key.csrf_token(&first));
    assert_ne!(key.csrf_token(&first), key.csrf_token(&second));
}

#[test]
fn the_csrf_token_of_another_session_is_refused() {
    let key = key(1);
    let first = session(&key);
    let second = session(&key);

    assert!(!key.csrf_matches(&first, &key.csrf_token(&second)));
}

#[test]
fn a_changed_empty_or_foreign_csrf_token_is_refused() {
    let key = key(1);
    let session = session(&key);
    let token = key.csrf_token(&session);

    assert!(!key.csrf_matches(&session, &corrupted(&token)));
    assert!(!key.csrf_matches(&session, ""));
    assert!(!key.csrf_matches(&session, &token.chars().skip(1).collect::<String>()));
    assert!(!key.csrf_matches(&session, &format!("{token}A")));
    assert!(
        !SessionKey::from_secret(&secret(2))
            .unwrap()
            .csrf_matches(&session, &token)
    );
}

#[test]
fn the_csrf_token_survives_the_cookie_it_belongs_to() {
    let key = key(1);
    let before = session(&key);
    let token = key.csrf_token(&before);

    let after = key.open(&key.seal(&before).unwrap(), at(NOW)).unwrap();

    assert!(key.csrf_matches(&after, &token));
}

#[test]
fn a_random_key_seals_and_opens_and_two_random_keys_differ() {
    let (first, second) = (SessionKey::random().unwrap(), SessionKey::random().unwrap());
    let session = first
        .begin("dev", "dev", Attributes::default(), at(NOW), TTL)
        .unwrap();
    let cookie = first.seal(&session).unwrap();

    assert_eq!(first.open(&cookie, at(NOW)), Ok(session));
    assert_eq!(second.open(&cookie, at(NOW)), Err(SessionError::Tampered));
}

#[test]
fn a_session_does_not_print_its_csrf_secret() {
    let key = key(1);
    let session = session(&key);

    let shown = format!("{session:?}");

    assert!(
        !shown.contains(&format!("{:?}", session.csrf_secret)),
        "{shown}"
    );
    assert!(!shown.contains("csrf_secret"), "{shown}");
    assert!(shown.contains("ann"), "{shown}");
}
