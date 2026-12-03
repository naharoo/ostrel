use serde_json::json;

use super::*;
use crate::jwt::{AlgorithmError, KeyAlgorithmError, KeySelectionError, KeyType, SignatureError};
use crate::test_support::{TestKey, b64, hmac_token, object, unsigned_token};

const ACCEPTED: &[JwsAlgorithm] = &[
    JwsAlgorithm::Rs256,
    JwsAlgorithm::Ps256,
    JwsAlgorithm::Es256,
    JwsAlgorithm::EdDsa,
];

fn claims() -> Value {
    json!({"iss": "https://issuer.example", "sub": "billing-worker"})
}

fn malformed(token: &str) -> JwsMalformation {
    match UnverifiedJws::parse(token) {
        Err(JwsError::Malformed(malformation)) => malformation,
        other => panic!("expected a malformed token, got {other:?}"),
    }
}

#[test]
fn parse_reads_the_header_members_and_the_claims() {
    let token = TestKey::ed25519(1).sign(
        &json!({"alg": "EdDSA", "kid": "k1", "typ": "at+jwt"}),
        &claims(),
    );
    let jws = UnverifiedJws::parse(&token).unwrap();
    assert_eq!(jws.algorithm_name(), "EdDSA");
    assert_eq!(jws.key_id(), Some("k1"));
    assert_eq!(jws.issuer(), Some("https://issuer.example"));
}

#[test]
fn issuer_is_absent_when_iss_is_missing_or_not_a_string() {
    for claims in [json!({"sub": "a"}), json!({"iss": 3})] {
        let token = TestKey::ed25519(1).sign(&json!({"alg": "EdDSA"}), &claims);
        assert_eq!(UnverifiedJws::parse(&token).unwrap().issuer(), None);
    }
}

#[test]
fn parse_rejects_a_token_without_exactly_three_parts() {
    assert_eq!(malformed("a.b"), JwsMalformation::PartCount { found: 2 });
    assert_eq!(
        malformed("a.b.c.d.e"),
        JwsMalformation::PartCount { found: 5 }
    );
    assert_eq!(malformed(""), JwsMalformation::PartCount { found: 1 });
}

#[test]
fn parse_rejects_invalid_base64url_in_each_part() {
    let header = b64(br#"{"alg":"EdDSA"}"#);
    let body = b64(br#"{"sub":"a"}"#);
    assert_eq!(
        malformed(&format!("%%.{body}.AA")),
        JwsMalformation::InvalidBase64 {
            part: JwsPart::Header
        }
    );
    assert_eq!(
        malformed(&format!("{header}.{body}=.AA")),
        JwsMalformation::InvalidBase64 {
            part: JwsPart::Claims
        }
    );
    assert_eq!(
        malformed(&format!("{header}.{body}.A+/")),
        JwsMalformation::InvalidBase64 {
            part: JwsPart::Signature
        }
    );
}

#[test]
fn parse_rejects_a_header_or_claims_that_are_not_json_objects() {
    let header = b64(br#"{"alg":"EdDSA"}"#);
    let body = b64(br#"{"sub":"a"}"#);
    assert_eq!(
        malformed(&format!("{}.{body}.AA", b64(b"[1]"))),
        JwsMalformation::InvalidJson {
            part: JwsPart::Header
        }
    );
    assert_eq!(
        malformed(&format!("{header}.{}.AA", b64(b"not json"))),
        JwsMalformation::InvalidJson {
            part: JwsPart::Claims
        }
    );
}

#[test]
fn parse_rejects_a_header_without_a_string_alg() {
    let key = TestKey::ed25519(1);
    assert_eq!(
        malformed(&key.sign(&json!({"kid": "k1"}), &claims())),
        JwsMalformation::MissingAlgorithm
    );
    assert_eq!(
        malformed(&key.sign(&json!({"alg": 1}), &claims())),
        JwsMalformation::MissingAlgorithm
    );
}

#[test]
fn parse_rejects_kid_or_typ_that_are_not_strings() {
    let key = TestKey::ed25519(1);
    assert_eq!(
        malformed(&key.sign(&json!({"alg": "EdDSA", "kid": 1}), &claims())),
        JwsMalformation::InvalidHeaderMember { member: "kid" }
    );
    assert_eq!(
        malformed(&key.sign(&json!({"alg": "EdDSA", "typ": null}), &claims())),
        JwsMalformation::InvalidHeaderMember { member: "typ" }
    );
}

#[test]
fn parse_rejects_critical_header_extensions() {
    let token = TestKey::ed25519(1).sign(
        &json!({"alg": "EdDSA", "crit": ["exp"], "exp": 1}),
        &claims(),
    );
    assert_eq!(malformed(&token), JwsMalformation::CriticalHeader);
}

#[test]
fn algorithm_rejects_none_even_with_an_empty_signature() {
    let token = unsigned_token(&json!({"alg": "none"}), &claims());
    let jws = UnverifiedJws::parse(&token).unwrap();
    assert_eq!(
        jws.algorithm(ACCEPTED),
        Err(JwsError::Algorithm(AlgorithmError::None))
    );
}

#[test]
fn verify_rejects_none_whatever_the_keys() {
    let token = unsigned_token(&json!({"alg": "none", "kid": "r1"}), &claims());
    let result = UnverifiedJws::parse(&token)
        .unwrap()
        .verify(ACCEPTED, &TestKey::rsa().key_set("r1"));
    assert_eq!(result, Err(JwsError::Algorithm(AlgorithmError::None)));
}

#[test]
fn verify_rejects_an_hmac_token_keyed_with_the_public_key() {
    let public_key = crate::test_support::unb64(crate::test_support::RSA_MODULUS);
    let token = hmac_token(
        &json!({"alg": "HS256", "kid": "r1"}),
        &claims(),
        &public_key,
    );
    let result = UnverifiedJws::parse(&token)
        .unwrap()
        .verify(ACCEPTED, &TestKey::rsa().key_set("r1"));
    assert_eq!(
        result,
        Err(JwsError::Algorithm(AlgorithmError::Hmac {
            name: "HS256".to_owned()
        }))
    );
}

#[test]
fn verify_rejects_a_supported_algorithm_that_is_not_accepted() {
    let token = TestKey::rsa().sign(&json!({"alg": "RS256", "kid": "r1"}), &claims());
    let result = UnverifiedJws::parse(&token)
        .unwrap()
        .verify(&[JwsAlgorithm::EdDsa], &TestKey::rsa().key_set("r1"));
    assert_eq!(
        result,
        Err(JwsError::AlgorithmNotAccepted {
            algorithm: JwsAlgorithm::Rs256
        })
    );
}

#[test]
fn verify_returns_the_header_and_claims_of_a_valid_token() {
    let key = TestKey::ed25519(1);
    let token = key.sign(
        &json!({"alg": "EdDSA", "kid": "k1", "typ": "at+jwt"}),
        &claims(),
    );
    let verified = UnverifiedJws::parse(&token)
        .unwrap()
        .verify(ACCEPTED, &key.key_set("k1"))
        .unwrap();
    assert_eq!(
        verified,
        VerifiedJws {
            algorithm: JwsAlgorithm::EdDsa,
            key_id: Some("k1".to_owned()),
            token_type: Some("at+jwt".to_owned()),
            claims: object(claims()),
        }
    );
}

#[test]
fn verify_rejects_a_token_whose_kid_is_not_in_the_set() {
    let key = TestKey::ed25519(1);
    let token = key.sign(&json!({"alg": "EdDSA", "kid": "other"}), &claims());
    assert_eq!(
        UnverifiedJws::parse(&token)
            .unwrap()
            .verify(ACCEPTED, &key.key_set("k1")),
        Err(JwsError::KeySelection(KeySelectionError::UnknownKey {
            kid: Some("other".to_owned())
        }))
    );
}

#[test]
fn verify_rejects_an_algorithm_that_does_not_match_the_selected_key() {
    let token = TestKey::es256().sign(&json!({"alg": "ES256", "kid": "r1"}), &claims());
    assert_eq!(
        UnverifiedJws::parse(&token)
            .unwrap()
            .verify(ACCEPTED, &TestKey::rsa().key_set("r1")),
        Err(JwsError::KeySelection(KeySelectionError::Key(
            KeyAlgorithmError::KeyTypeMismatch {
                algorithm: JwsAlgorithm::Es256,
                key_type: KeyType::Rsa
            }
        )))
    );
}

#[test]
fn verify_rejects_claims_changed_after_signing() {
    let key = TestKey::ed25519(1);
    let token = key.sign(&json!({"alg": "EdDSA", "kid": "k1"}), &claims());
    let mut parts: Vec<&str> = token.split('.').collect();
    let forged = b64(json!({"iss": "https://issuer.example", "sub": "admin"})
        .to_string()
        .as_bytes());
    parts[1] = &forged;
    let tampered = parts.join(".");
    assert_eq!(
        UnverifiedJws::parse(&tampered)
            .unwrap()
            .verify(ACCEPTED, &key.key_set("k1")),
        Err(JwsError::Signature(SignatureError::Invalid))
    );
}

#[test]
fn debug_output_shows_neither_the_claims_nor_the_signature() {
    let token = TestKey::ed25519(1).sign(&json!({"alg": "EdDSA", "kid": "k1"}), &claims());
    assert_eq!(
        format!("{:?}", UnverifiedJws::parse(&token).unwrap()),
        r#"UnverifiedJws { alg: "EdDSA", kid: Some("k1"), typ: None, .. }"#
    );
}
