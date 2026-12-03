use serde_json::{Value, json};

use super::*;
use crate::client::{SigningKeySet, SigningKeyStatus, TokenSigningAlgorithm};
use crate::jwt::VerificationKey;
use crate::test_support::{FAILING_RANDOM, b64};

fn entry(key: &GeneratedSigningKey) -> Value {
    serde_json::from_str(&key.to_json()).unwrap()
}

fn as_set(key: &GeneratedSigningKey) -> SigningKeySet {
    SigningKeySet::from_json(json!({ "keys": [entry(key)] }).to_string().as_bytes()).unwrap()
}

#[test]
fn generates_an_ed25519_entry_that_loads_as_the_active_signing_key() {
    let key = generate_signing_key(TokenSigningAlgorithm::EdDsa, SigningKeyStatus::Active).unwrap();
    let generated = entry(&key);
    assert_eq!(generated["status"], json!("active"));
    assert_eq!(generated["jwk"]["kty"], json!("OKP"));
    assert_eq!(generated["jwk"]["crv"], json!("Ed25519"));
    let set = as_set(&key);
    assert_eq!(set.active_kid(), key.kid());
    assert_eq!(set.active_algorithm(), TokenSigningAlgorithm::EdDsa);
}

#[test]
fn generates_a_p256_entry_that_loads_as_the_active_signing_key() {
    let key = generate_signing_key(TokenSigningAlgorithm::Es256, SigningKeyStatus::Active).unwrap();
    let generated = entry(&key);
    assert_eq!(generated["jwk"]["kty"], json!("EC"));
    assert_eq!(generated["jwk"]["crv"], json!("P-256"));
    let set = as_set(&key);
    assert_eq!(set.active_algorithm(), TokenSigningAlgorithm::Es256);
    let token = set
        .sign(None, &crate::test_support::object(json!({"sub": "a"})))
        .unwrap();
    assert_eq!(token.split('.').count(), 3);
}

#[test]
fn writes_the_requested_status() {
    let key =
        generate_signing_key(TokenSigningAlgorithm::EdDsa, SigningKeyStatus::VerifyOnly).unwrap();
    assert_eq!(entry(&key)["status"], json!("verify_only"));
}

#[test]
fn the_kid_is_the_jwk_thumbprint_of_the_public_key() {
    for algorithm in [TokenSigningAlgorithm::EdDsa, TokenSigningAlgorithm::Es256] {
        let key = generate_signing_key(algorithm, SigningKeyStatus::Active).unwrap();
        let generated = entry(&key);
        let thumbprint = VerificationKey::from_jwk(&generated["jwk"])
            .unwrap()
            .thumbprint();
        assert_eq!(key.kid(), thumbprint);
        assert_eq!(generated["kid"], json!(thumbprint));
    }
}

#[test]
fn every_generated_key_is_new() {
    let first =
        generate_signing_key(TokenSigningAlgorithm::EdDsa, SigningKeyStatus::Active).unwrap();
    let second =
        generate_signing_key(TokenSigningAlgorithm::EdDsa, SigningKeyStatus::Active).unwrap();
    assert_ne!(first.kid(), second.kid());
    assert_ne!(entry(&first)["jwk"]["d"], entry(&second)["jwk"]["d"]);
}

#[test]
fn debug_output_shows_the_kid_but_not_the_private_key() {
    let key = generate_signing_key(TokenSigningAlgorithm::Es256, SigningKeyStatus::Active).unwrap();
    assert_eq!(
        format!("{key:?}"),
        format!("GeneratedSigningKey {{ kid: {:?}, .. }}", key.kid())
    );
}

#[test]
fn ec_private_scalar_is_read_from_a_pkcs8_document() {
    let rng = SystemRandom::new();
    let document = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let scalar = ec_private_scalar(document.as_ref()).unwrap();
    assert_eq!(scalar.len(), 32);
}

#[test]
fn a_random_source_that_fails_is_reported() {
    assert_eq!(
        ed25519_key(&FAILING_RANDOM),
        Err(KeygenError::RandomUnavailable)
    );
}

#[test]
fn ec_private_scalar_rejects_documents_of_another_structure() {
    let rng = SystemRandom::new();
    let document = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let bytes = document.as_ref();
    let cases: Vec<Vec<u8>> = vec![
        Vec::new(),
        vec![0x30],
        vec![0x31, 0x00],
        vec![0x30, 0x81],
        vec![0x30, 0x05, 0x02],
        bytes[..bytes.len() - 70].to_vec(),
        vec![0x30, 0x03, 0x02, 0x01, 0x00],
        vec![0x30, 0x80, 0x00],
        vec![0x30, 0x83, 0x00, 0x00, 0x01, 0x00],
        vec![0x30, 0x82, 0x00, 0x01, 0x00],
        b64(bytes).into_bytes(),
    ];
    for case in cases {
        assert_eq!(
            ec_private_scalar(&case),
            Err(KeygenError::UnexpectedPkcs8),
            "{case:?}"
        );
    }
}
