use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::json;

use super::*;

fn key(byte: u8) -> String {
    BASE64.encode([byte; 32])
}

fn document(entries: &[(&str, &str, String)]) -> String {
    let keys: Vec<_> = entries
        .iter()
        .map(|(id, status, key)| json!({"id": id, "status": status, "key": key}))
        .collect();
    json!({ "keys": keys }).to_string()
}

#[test]
fn a_document_of_an_active_and_a_decrypt_only_key_parses_with_both() {
    let parsed = KeyDocument::parse(&document(&[
        ("pk-new", "active", key(1)),
        ("pk-old", "decrypt_only", key(2)),
    ]))
    .expect("parses");

    assert_eq!(parsed.active_id(), "pk-new");
    assert_eq!(parsed.keys().len(), 2);
    assert_eq!(parsed.keys()[0].id, "pk-new");
    assert_eq!(parsed.keys()[0].status, MasterKeyStatus::Active);
    assert_eq!(parsed.keys()[1].status, MasterKeyStatus::DecryptOnly);
    assert_eq!(parsed.keys()[0].bytes.as_bytes(), &[1; 32]);
}

#[test]
fn a_document_without_an_active_key_is_refused() {
    for entries in [vec![], vec![("pk-old", "decrypt_only", key(2))]] {
        assert_eq!(
            KeyDocument::parse(&document(&entries)).map(|_| ()),
            Err(KeyDocumentError::NoActiveKey)
        );
    }
}

#[test]
fn a_document_with_two_active_keys_is_refused_naming_both() {
    let error = KeyDocument::parse(&document(&[
        ("pk-a", "active", key(1)),
        ("pk-b", "active", key(2)),
    ]))
    .map(|_| ())
    .expect_err("two keys encrypt");

    assert_eq!(
        error,
        KeyDocumentError::MoreThanOneActiveKey {
            ids: vec!["pk-a".to_owned(), "pk-b".to_owned()]
        }
    );
}

#[test]
fn two_keys_of_one_id_are_refused() {
    assert_eq!(
        KeyDocument::parse(&document(&[
            ("pk-a", "active", key(1)),
            ("pk-a", "decrypt_only", key(2)),
        ]))
        .map(|_| ()),
        Err(KeyDocumentError::DuplicateId {
            id: "pk-a".to_owned()
        })
    );
}

#[test]
fn a_key_without_an_id_is_refused() {
    assert_eq!(
        KeyDocument::parse(&document(&[("", "active", key(1))])).map(|_| ()),
        Err(KeyDocumentError::EmptyId)
    );
}

#[test]
fn a_key_that_is_not_base64_is_refused() {
    assert_eq!(
        KeyDocument::parse(&document(&[("pk-a", "active", "not base64!".to_owned())])).map(|_| ()),
        Err(KeyDocumentError::KeyNotBase64 {
            id: "pk-a".to_owned()
        })
    );
}

#[test]
fn a_key_of_another_length_than_thirty_two_bytes_is_refused() {
    for length in [0usize, 31, 33] {
        assert_eq!(
            KeyDocument::parse(&document(&[(
                "pk-a",
                "active",
                BASE64.encode(vec![9u8; length])
            )]))
            .map(|_| ()),
            Err(KeyDocumentError::WrongKeyLength {
                id: "pk-a".to_owned(),
                len: length
            }),
            "{length} bytes"
        );
    }
}

#[test]
fn a_document_that_is_not_the_shape_of_the_keys_document_is_malformed() {
    for text in [
        "not json",
        "{}",
        r#"{"keys":[{"id":"a","status":"retired","key":"x"}]}"#,
        r#"{"keys":[{"id":"a","status":"active"}]}"#,
        r#"{"keys":[],"extra":1}"#,
    ] {
        assert!(
            matches!(
                KeyDocument::parse(text),
                Err(KeyDocumentError::Malformed { .. })
            ),
            "{text}"
        );
    }
}

#[test]
fn a_keys_debug_never_shows_its_bytes() {
    let parsed = KeyDocument::parse(&document(&[("pk-a", "active", key(7))])).expect("parses");

    let shown = format!("{parsed:?}");

    assert!(shown.contains("pk-a"));
    assert!(!shown.contains(&key(7)));
    assert!(!shown.contains('7'));
}
