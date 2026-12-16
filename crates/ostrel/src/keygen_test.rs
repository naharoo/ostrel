use serde_json::{Value, json};

use super::*;

#[test]
fn a_payload_keys_document_holds_one_active_master_key_the_static_provider_reads() {
    let document = keys_document(KeyKind::Payload, None).expect("the key generates");

    let parsed = ostrel_crypto::KeyDocument::parse(&document).expect("the provider reads it");

    assert_eq!(parsed.keys().len(), 1);
    assert_eq!(
        parsed.active().status,
        ostrel_crypto::MasterKeyStatus::Active
    );
    assert!(parsed.active_id().starts_with("pk-"));
}

#[test]
fn a_payload_keys_document_is_the_entry_as_the_only_key() {
    let document = keys_document(KeyKind::Payload, None).expect("the key generates");
    let printed: Value = serde_json::from_str(&document).expect("the document is json");

    assert_eq!(printed["keys"].as_array().map(Vec::len), Some(1));
    assert_eq!(printed["keys"][0]["status"], json!("active"));
    assert_eq!(
        document,
        format!(
            r#"{{"keys":[{}]}}"#,
            printed["keys"][0].to_string()
        )
    );
}

#[test]
fn a_payload_key_has_no_signing_algorithm() {
    let error = keys_document(KeyKind::Payload, Some(TokenSigningAlgorithm::EdDsa))
        .expect_err("--alg belongs to a signing key");

    assert_eq!(error, KeygenRefused::AlgorithmWithoutSigningKey);
    assert_eq!(
        error.to_string(),
        "--alg names the algorithm of a signing key; a payload key has none"
    );
}

#[test]
fn a_signing_keys_document_holds_the_generated_key_as_its_only_entry() {
    let document = keys_document(KeyKind::Signing, None).expect("the key generates");
    let printed: Value = serde_json::from_str(&document).expect("the document is json");

    assert_eq!(
        printed["keys"].as_array().map(Vec::len),
        Some(1),
        "one key is generated"
    );
    assert_eq!(printed["keys"][0]["status"], json!("active"));
}
