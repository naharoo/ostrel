use serde_json::{Value, json};

use super::*;
use crate::jwt::{JwkError, JwsAlgorithm, KeyType, UnverifiedJws};
use crate::test_support::{TestKey, b64, decode_part, object};

fn entry(kid: &str, status: &str, jwk: Value) -> Value {
    let mut entry = object(json!({"kid": kid, "status": status}));
    entry.insert("jwk".to_owned(), jwk);
    Value::Object(entry)
}

fn parse(entries: &[Value]) -> Result<SigningKeySet, SigningKeysError> {
    SigningKeySet::from_json(json!({ "keys": entries }).to_string().as_bytes())
}

fn active_and_verify_only() -> SigningKeySet {
    parse(&[
        entry("sk-new", "active", TestKey::ed25519_private_jwk(1)),
        entry(
            "sk-old",
            "verify_only",
            TestKey::ed25519(2).public_jwk("ignored"),
        ),
    ])
    .unwrap()
}

#[test]
fn from_json_takes_the_active_key_for_signing() {
    let keys = active_and_verify_only();
    assert_eq!(keys.active_kid(), "sk-new");
    assert_eq!(keys.active_algorithm(), TokenSigningAlgorithm::EdDsa);
}

#[test]
fn from_json_accepts_an_es256_active_key() {
    let keys = parse(&[entry("sk-ec", "active", TestKey::es256_private_jwk())]).unwrap();
    assert_eq!(keys.active_algorithm(), TokenSigningAlgorithm::Es256);
}

#[test]
fn jwks_publishes_the_public_part_of_every_key_and_no_private_member() {
    let keys = active_and_verify_only();
    let new = TestKey::ed25519_private_jwk(1);
    let old = TestKey::ed25519(2).public_jwk("ignored");
    assert_eq!(
        keys.jwks(),
        json!({"keys": [
            {"kty": "OKP", "crv": "Ed25519", "x": new["x"], "kid": "sk-new", "use": "sig", "alg": "EdDSA"},
            {"kty": "OKP", "crv": "Ed25519", "x": old["x"], "kid": "sk-old", "use": "sig", "alg": "EdDSA"},
        ]})
    );
}

#[test]
fn jwks_never_publishes_the_private_member_of_a_verify_only_key() {
    let keys = parse(&[
        entry("sk-ec", "active", TestKey::es256_private_jwk()),
        entry("sk-old", "verify_only", TestKey::ed25519_private_jwk(2)),
    ])
    .unwrap();
    let old = TestKey::ed25519_private_jwk(2);
    assert_eq!(
        keys.jwks(),
        json!({"keys": [
            {"kty": "EC", "crv": "P-256", "x": crate::test_support::P256_X, "y": crate::test_support::P256_Y, "kid": "sk-ec", "use": "sig", "alg": "ES256"},
            {"kty": "OKP", "crv": "Ed25519", "x": old["x"], "kid": "sk-old", "use": "sig", "alg": "EdDSA"},
        ]})
    );
}

#[test]
fn verification_keys_hold_every_key_of_the_set() {
    let keys = active_and_verify_only();
    assert!(keys.verification_keys().contains_kid(Some("sk-new")));
    assert!(keys.verification_keys().contains_kid(Some("sk-old")));
    assert_eq!(keys.verification_keys().len(), 2);
}

#[test]
fn from_json_requires_an_active_key() {
    assert_eq!(
        parse(&[entry(
            "sk-old",
            "verify_only",
            TestKey::ed25519(2).public_jwk("x")
        )])
        .unwrap_err(),
        SigningKeysError::NoActiveKey
    );
    assert_eq!(parse(&[]).unwrap_err(), SigningKeysError::NoActiveKey);
}

#[test]
fn from_json_rejects_more_than_one_active_key() {
    assert_eq!(
        parse(&[
            entry("sk-a", "active", TestKey::ed25519_private_jwk(1)),
            entry("sk-b", "active", TestKey::ed25519_private_jwk(2)),
        ])
        .unwrap_err(),
        SigningKeysError::MultipleActiveKeys {
            kids: vec!["sk-a".to_owned(), "sk-b".to_owned()]
        }
    );
}

#[test]
fn from_json_rejects_a_duplicate_kid() {
    assert_eq!(
        parse(&[
            entry("sk-a", "active", TestKey::ed25519_private_jwk(1)),
            entry("sk-a", "verify_only", TestKey::ed25519(2).public_jwk("x")),
        ])
        .unwrap_err(),
        SigningKeysError::DuplicateKid {
            kid: "sk-a".to_owned()
        }
    );
}

#[test]
fn from_json_rejects_an_empty_kid() {
    assert_eq!(
        parse(&[entry("", "active", TestKey::ed25519_private_jwk(1))]).unwrap_err(),
        SigningKeysError::EmptyKid { index: 0 }
    );
}

#[test]
fn from_json_rejects_an_unknown_status() {
    assert_eq!(
        parse(&[entry("sk-a", "primary", TestKey::ed25519_private_jwk(1))]).unwrap_err(),
        SigningKeysError::UnknownStatus {
            kid: "sk-a".to_owned(),
            status: "primary".to_owned()
        }
    );
}

#[test]
fn from_json_rejects_a_document_that_does_not_parse_without_echoing_it() {
    let documents: [&[u8]; 4] = [
        br#"{"keys": [{"kid": "sk-a", "status": "active", "jwk": {"d": "c2VjcmV0"}, "extra": 1}]}"#,
        b"not json",
        br#"{"keys": [{"status": "active", "jwk": {}}]}"#,
        b"{}",
    ];
    let errors: Vec<SigningKeysError> = documents
        .iter()
        .map(|document| SigningKeySet::from_json(document).unwrap_err())
        .collect();
    assert_eq!(
        errors,
        vec![
            SigningKeysError::InvalidDocument {
                line: 1,
                column: 79
            },
            SigningKeysError::InvalidDocument { line: 1, column: 2 },
            SigningKeysError::InvalidDocument {
                line: 1,
                column: 41
            },
            SigningKeysError::InvalidDocument { line: 1, column: 2 },
        ]
    );
    assert_eq!(
        errors[0].to_string(),
        r#"the signing keys are not a `{"keys": [{"kid", "status", "jwk"}]}` document (line 1, column 79)"#
    );
}

#[test]
fn from_json_rejects_a_malformed_jwk() {
    assert_eq!(
        parse(&[entry(
            "sk-a",
            "active",
            json!({"kty": "OKP", "crv": "Ed25519", "x": "%%"})
        )])
        .unwrap_err(),
        SigningKeysError::InvalidKey {
            kid: "sk-a".to_owned(),
            source: JwkError::InvalidBase64 { member: "x" }
        }
    );
}

#[test]
fn from_json_rejects_key_types_ostrel_does_not_sign_with() {
    assert_eq!(
        parse(&[
            entry("sk-a", "active", TestKey::ed25519_private_jwk(1)),
            entry("sk-rsa", "verify_only", TestKey::rsa().public_jwk("x")),
        ])
        .unwrap_err(),
        SigningKeysError::UnsupportedKeyType {
            kid: "sk-rsa".to_owned(),
            key_type: KeyType::Rsa
        }
    );
    let mut p384 = TestKey::es384().public_jwk("x");
    p384["d"] = json!(b64(&[1; 48]));
    assert_eq!(
        parse(&[entry("sk-384", "active", p384)]).unwrap_err(),
        SigningKeysError::UnsupportedKeyType {
            kid: "sk-384".to_owned(),
            key_type: KeyType::EcP384
        }
    );
}

#[test]
fn from_json_requires_the_private_member_of_the_active_key() {
    assert_eq!(
        parse(&[entry("sk-a", "active", TestKey::ed25519(1).public_jwk("x"))]).unwrap_err(),
        SigningKeysError::MissingPrivateKey {
            kid: "sk-a".to_owned()
        }
    );
}

#[test]
fn from_json_rejects_a_private_member_that_does_not_match_the_public_key() {
    let mut mismatched = TestKey::ed25519_private_jwk(1);
    mismatched["d"] = json!(b64(&[9; 32]));
    assert_eq!(
        parse(&[entry("sk-a", "active", mismatched)]).unwrap_err(),
        SigningKeysError::InvalidPrivateKey {
            kid: "sk-a".to_owned()
        }
    );
    let mut ec = TestKey::es256_private_jwk();
    ec["d"] = json!(b64(&[7; 32]));
    assert_eq!(
        parse(&[entry("sk-ec", "active", ec)]).unwrap_err(),
        SigningKeysError::InvalidPrivateKey {
            kid: "sk-ec".to_owned()
        }
    );
    let mut short = TestKey::ed25519_private_jwk(1);
    short["d"] = json!(b64(&[1; 31]));
    assert_eq!(
        parse(&[entry("sk-a", "active", short)]).unwrap_err(),
        SigningKeysError::InvalidPrivateKey {
            kid: "sk-a".to_owned()
        }
    );
    let mut garbled = TestKey::ed25519_private_jwk(1);
    garbled["d"] = json!("%%");
    assert_eq!(
        parse(&[entry("sk-a", "active", garbled)]).unwrap_err(),
        SigningKeysError::InvalidPrivateKey {
            kid: "sk-a".to_owned()
        }
    );
}

#[test]
fn sign_produces_a_token_that_the_published_keys_verify() {
    for keys in [
        active_and_verify_only(),
        parse(&[entry("sk-ec", "active", TestKey::es256_private_jwk())]).unwrap(),
    ] {
        let claims = object(json!({"sub": "billing-worker"}));
        let token = keys.sign(Some("at+jwt"), &claims).unwrap();
        let header = decode_part(&token, 0);
        assert_eq!(header["kid"], json!(keys.active_kid()));
        assert_eq!(header["typ"], json!("at+jwt"));
        let published = KeySet::from_jwks_document(keys.jwks().to_string().as_bytes()).unwrap();
        let verified = UnverifiedJws::parse(&token)
            .unwrap()
            .verify(&[JwsAlgorithm::EdDsa, JwsAlgorithm::Es256], &published)
            .unwrap();
        assert_eq!(verified.claims, claims);
        assert_eq!(verified.key_id.as_deref(), Some(keys.active_kid()));
    }
}

#[test]
fn sign_without_a_token_type_leaves_typ_out() {
    let token = active_and_verify_only()
        .sign(None, &object(json!({"sub": "a"})))
        .unwrap();
    assert_eq!(
        decode_part(&token, 0),
        json!({"alg": "EdDSA", "kid": "sk-new"})
    );
}

#[test]
fn debug_output_names_the_kids_but_no_key_material() {
    assert_eq!(
        format!("{:?}", active_and_verify_only()),
        r#"SigningKeySet { active: "sk-new", kids: [Some("sk-new"), Some("sk-old")], .. }"#
    );
}

#[test]
fn from_json_rejects_a_jwk_that_is_not_an_object() {
    assert_eq!(
        parse(&[entry("sk-a", "active", json!("OKP"))]).unwrap_err(),
        SigningKeysError::InvalidKey {
            kid: "sk-a".to_owned(),
            source: JwkError::NotAnObject
        }
    );
}
