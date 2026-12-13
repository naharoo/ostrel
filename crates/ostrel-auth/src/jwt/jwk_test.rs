use serde_json::json;

use super::*;
use crate::jwt::AlgorithmError;
use crate::test_support::{TestKey, b64, signing_input, unb64};

fn signed(key: &TestKey, algorithm: &str) -> (String, Vec<u8>) {
    let header = json!({"alg": algorithm});
    let claims = json!({"sub": "billing-worker"});
    let token = key.sign(&header, &claims);
    let (input, signature) = token.rsplit_once('.').unwrap();
    (input.to_owned(), unb64(signature))
}

fn key(jwk: &Value) -> VerificationKey {
    VerificationKey::from_jwk(jwk).unwrap()
}

#[test]
fn a_key_id_a_token_names_is_shown_escaped_and_cut_in_the_refusal_to_select_a_key() {
    let forged = KeySelectionError::UnknownKey {
        kid: Some("k\nINFO forged".to_owned()),
    };
    let flood = KeySelectionError::AmbiguousKey {
        kid: Some("k".repeat(10_000)),
    };

    assert_eq!(
        forged.to_string(),
        r#"no key with kid Some("k\nINFO forged")"#
    );
    assert_eq!(
        flood.to_string(),
        format!(r#"more than one key fits kid Some("{}"…)"#, "k".repeat(64))
    );
}

#[test]
fn from_jwk_reads_rsa_ec_and_okp_keys_with_their_kid() {
    let cases = [
        (TestKey::rsa(), KeyType::Rsa),
        (TestKey::es256(), KeyType::EcP256),
        (TestKey::es384(), KeyType::EcP384),
        (TestKey::ed25519(1), KeyType::Ed25519),
    ];
    for (test_key, key_type) in cases {
        let parsed = key(&test_key.public_jwk("k1"));
        assert_eq!(parsed.kid(), Some("k1"));
        assert_eq!(parsed.key_type(), key_type);
    }
}

#[test]
fn from_jwk_accepts_a_key_without_kid() {
    let mut jwk = TestKey::ed25519(1).public_jwk("k1");
    jwk.as_object_mut().unwrap().remove("kid");
    assert_eq!(key(&jwk).kid(), None);
}

#[test]
fn from_jwk_rejects_a_value_that_is_not_an_object() {
    assert_eq!(
        VerificationKey::from_jwk(&json!(["RSA"])).unwrap_err(),
        JwkError::NotAnObject
    );
}

#[test]
fn from_jwk_rejects_missing_members() {
    let cases = [
        (json!({"n": RSA_N, "e": "AQAB"}), "kty"),
        (json!({"kty": "RSA", "e": "AQAB"}), "n"),
        (json!({"kty": "RSA", "n": RSA_N}), "e"),
        (json!({"kty": "EC", "x": "AA", "y": "AA"}), "crv"),
        (json!({"kty": "EC", "crv": "P-256", "y": "AA"}), "x"),
        (json!({"kty": "EC", "crv": "P-256", "x": "AA"}), "y"),
        (json!({"kty": "OKP", "crv": "Ed25519"}), "x"),
    ];
    for (jwk, member) in cases {
        assert_eq!(
            VerificationKey::from_jwk(&jwk).unwrap_err(),
            JwkError::MissingMember { member },
            "{jwk}"
        );
    }
}

const RSA_N: &str = crate::test_support::RSA_MODULUS;

#[test]
fn from_jwk_rejects_members_of_the_wrong_json_type() {
    let cases = [
        (json!({"kty": 1}), "kty"),
        (
            json!({"kty": "RSA", "n": RSA_N, "e": "AQAB", "kid": 7}),
            "kid",
        ),
        (
            json!({"kty": "RSA", "n": RSA_N, "e": "AQAB", "use": true}),
            "use",
        ),
        (
            json!({"kty": "RSA", "n": RSA_N, "e": "AQAB", "alg": ["RS256"]}),
            "alg",
        ),
        (json!({"kty": "RSA", "n": 5, "e": "AQAB"}), "n"),
    ];
    for (jwk, member) in cases {
        assert_eq!(
            VerificationKey::from_jwk(&jwk).unwrap_err(),
            JwkError::InvalidMember { member },
            "{jwk}"
        );
    }
}

#[test]
fn from_jwk_rejects_unsupported_key_types_curves_and_uses() {
    assert_eq!(
        VerificationKey::from_jwk(&json!({"kty": "oct", "k": "c2VjcmV0"})).unwrap_err(),
        JwkError::UnsupportedKeyType {
            kty: "oct".to_owned()
        }
    );
    assert_eq!(
        VerificationKey::from_jwk(&json!({"kty": "EC", "crv": "P-521", "x": "AA", "y": "AA"}))
            .unwrap_err(),
        JwkError::UnsupportedCurve {
            crv: "P-521".to_owned()
        }
    );
    assert_eq!(
        VerificationKey::from_jwk(&json!({"kty": "OKP", "crv": "X25519", "x": "AA"})).unwrap_err(),
        JwkError::UnsupportedCurve {
            crv: "X25519".to_owned()
        }
    );
    let mut encryption = TestKey::rsa().public_jwk("k1");
    encryption["use"] = json!("enc");
    assert_eq!(
        VerificationKey::from_jwk(&encryption).unwrap_err(),
        JwkError::UnsupportedUse {
            value: "enc".to_owned()
        }
    );
}

#[test]
fn from_jwk_accepts_use_sig() {
    let mut jwk = TestKey::rsa().public_jwk("k1");
    jwk["use"] = json!("sig");
    assert_eq!(key(&jwk).key_type(), KeyType::Rsa);
}

#[test]
fn from_jwk_rejects_a_declared_algorithm_that_is_none_hmac_or_unknown() {
    let cases = [
        ("none", AlgorithmError::None),
        (
            "HS256",
            AlgorithmError::Hmac {
                name: "HS256".to_owned(),
            },
        ),
        (
            "RSA-OAEP",
            AlgorithmError::Unsupported {
                name: "RSA-OAEP".to_owned(),
            },
        ),
    ];
    for (declared, error) in cases {
        let mut jwk = TestKey::rsa().public_jwk("k1");
        jwk["alg"] = json!(declared);
        assert_eq!(
            VerificationKey::from_jwk(&jwk).unwrap_err(),
            JwkError::DeclaredAlgorithm(error)
        );
    }
}

#[test]
fn from_jwk_rejects_invalid_base64url() {
    let mut jwk = TestKey::ed25519(1).public_jwk("k1");
    jwk["x"] = json!("not base64url!");
    assert_eq!(
        VerificationKey::from_jwk(&jwk).unwrap_err(),
        JwkError::InvalidBase64 { member: "x" }
    );
    let mut padded = TestKey::rsa().public_jwk("k1");
    padded["e"] = json!("AQAB==");
    assert_eq!(
        VerificationKey::from_jwk(&padded).unwrap_err(),
        JwkError::InvalidBase64 { member: "e" }
    );
}

#[test]
fn from_jwk_rejects_coordinates_of_the_wrong_length_for_the_curve() {
    let mut ed25519 = TestKey::ed25519(1).public_jwk("k1");
    ed25519["x"] = json!(b64(&[1; 31]));
    assert_eq!(
        VerificationKey::from_jwk(&ed25519).unwrap_err(),
        JwkError::InvalidKeyLength { member: "x" }
    );
    let mut p256 = TestKey::es256().public_jwk("k1");
    p256["y"] = json!(b64(&[1; 48]));
    assert_eq!(
        VerificationKey::from_jwk(&p256).unwrap_err(),
        JwkError::InvalidKeyLength { member: "y" }
    );
}

#[test]
fn verify_accepts_valid_signatures_for_every_key_type() {
    let cases = [
        (TestKey::rsa(), JwsAlgorithm::Rs256, "RS256"),
        (TestKey::rsa(), JwsAlgorithm::Rs384, "RS384"),
        (TestKey::rsa(), JwsAlgorithm::Rs512, "RS512"),
        (TestKey::rsa(), JwsAlgorithm::Ps256, "PS256"),
        (TestKey::rsa(), JwsAlgorithm::Ps384, "PS384"),
        (TestKey::rsa(), JwsAlgorithm::Ps512, "PS512"),
        (TestKey::es256(), JwsAlgorithm::Es256, "ES256"),
        (TestKey::es384(), JwsAlgorithm::Es384, "ES384"),
        (TestKey::ed25519(1), JwsAlgorithm::EdDsa, "EdDSA"),
    ];
    for (test_key, algorithm, name) in cases {
        let (input, signature) = signed(&test_key, name);
        let parsed = key(&test_key.public_jwk("k1"));
        assert_eq!(
            parsed.verify(algorithm, input.as_bytes(), &signature),
            Ok(()),
            "{name}"
        );
    }
}

#[test]
fn verify_rejects_a_signature_over_other_content() {
    let test_key = TestKey::ed25519(1);
    let (_, signature) = signed(&test_key, "EdDSA");
    let other = signing_input(&json!({"alg": "EdDSA"}), &json!({"sub": "intruder"}));
    assert_eq!(
        key(&test_key.public_jwk("k1")).verify(JwsAlgorithm::EdDsa, other.as_bytes(), &signature),
        Err(SignatureError::Invalid)
    );
}

#[test]
fn verify_rejects_a_signature_made_with_another_key() {
    let (input, signature) = signed(&TestKey::ed25519(2), "EdDSA");
    assert_eq!(
        key(&TestKey::ed25519(1).public_jwk("k1")).verify(
            JwsAlgorithm::EdDsa,
            input.as_bytes(),
            &signature
        ),
        Err(SignatureError::Invalid)
    );
}

#[test]
fn accepts_rejects_an_algorithm_of_another_key_family() {
    let cases = [
        (TestKey::rsa(), JwsAlgorithm::Es256, KeyType::Rsa),
        (TestKey::rsa(), JwsAlgorithm::EdDsa, KeyType::Rsa),
        (TestKey::es256(), JwsAlgorithm::Rs256, KeyType::EcP256),
        (TestKey::es256(), JwsAlgorithm::Es384, KeyType::EcP256),
        (TestKey::es384(), JwsAlgorithm::Es256, KeyType::EcP384),
        (TestKey::ed25519(1), JwsAlgorithm::Ps256, KeyType::Ed25519),
        (TestKey::ed25519(1), JwsAlgorithm::Es256, KeyType::Ed25519),
    ];
    for (test_key, algorithm, key_type) in cases {
        let parsed = key(&test_key.public_jwk("k1"));
        let mismatch = KeyAlgorithmError::KeyTypeMismatch {
            algorithm,
            key_type,
        };
        assert_eq!(parsed.accepts(algorithm), Err(mismatch.clone()));
        assert_eq!(
            parsed.verify(algorithm, b"input", b"signature"),
            Err(SignatureError::Key(mismatch))
        );
    }
}

#[test]
fn accepts_rejects_an_algorithm_other_than_the_one_the_key_declares() {
    let mut jwk = TestKey::rsa().public_jwk("k1");
    jwk["alg"] = json!("RS256");
    let parsed = key(&jwk);
    assert_eq!(parsed.accepts(JwsAlgorithm::Rs256), Ok(()));
    assert_eq!(
        parsed.accepts(JwsAlgorithm::Ps256),
        Err(KeyAlgorithmError::DeclaredAlgorithmMismatch {
            declared: JwsAlgorithm::Rs256,
            algorithm: JwsAlgorithm::Ps256
        })
    );
}

#[test]
fn rsa_algorithms_reject_a_modulus_shorter_than_2048_bits() {
    let short = json!({"kty": "RSA", "n": b64(&[0xC5; 128]), "e": "AQAB"});
    assert_eq!(
        key(&short).verify(JwsAlgorithm::Rs256, b"input", &[0; 128]),
        Err(SignatureError::Invalid)
    );
}

#[test]
fn public_jwk_holds_only_public_members_and_the_kid() {
    let mut jwk = TestKey::ed25519(1).public_jwk("k1");
    jwk["d"] = json!(b64(&[1; 32]));
    jwk["use"] = json!("sig");
    let published = Value::Object(key(&jwk).public_jwk());
    assert_eq!(
        published,
        json!({"kty": "OKP", "crv": "Ed25519", "x": jwk["x"], "kid": "k1"})
    );
    let rsa = Value::Object(key(&TestKey::rsa().public_jwk("r1")).public_jwk());
    assert_eq!(
        rsa,
        json!({"kty": "RSA", "n": RSA_N, "e": "AQAB", "kid": "r1"})
    );
    let ec = TestKey::es256().public_jwk("e1");
    assert_eq!(Value::Object(key(&ec).public_jwk()), ec);
    let p384 = TestKey::es384().public_jwk("p1");
    assert_eq!(Value::Object(key(&p384).public_jwk()), p384);
    let mut anonymous = TestKey::ed25519(1).public_jwk("k1");
    anonymous.as_object_mut().unwrap().remove("kid");
    assert_eq!(Value::Object(key(&anonymous).public_jwk()), anonymous);
}

#[test]
fn thumbprint_is_the_rfc7638_sha256_of_the_required_members_in_lexical_order() {
    let jwk = TestKey::ed25519(1).public_jwk("k1");
    let canonical = format!(
        r#"{{"crv":"Ed25519","kty":"OKP","x":"{}"}}"#,
        jwk["x"].as_str().unwrap()
    );
    let expected = b64(ring::digest::digest(&ring::digest::SHA256, canonical.as_bytes()).as_ref());
    assert_eq!(key(&jwk).thumbprint(), expected);

    let ec = TestKey::es256().public_jwk("e1");
    let canonical = format!(
        r#"{{"crv":"P-256","kty":"EC","x":"{}","y":"{}"}}"#,
        ec["x"].as_str().unwrap(),
        ec["y"].as_str().unwrap()
    );
    let expected = b64(ring::digest::digest(&ring::digest::SHA256, canonical.as_bytes()).as_ref());
    assert_eq!(key(&ec).thumbprint(), expected);

    let rsa = TestKey::rsa().public_jwk("r1");
    let canonical = format!(r#"{{"e":"AQAB","kty":"RSA","n":"{RSA_N}"}}"#);
    let expected = b64(ring::digest::digest(&ring::digest::SHA256, canonical.as_bytes()).as_ref());
    assert_eq!(key(&rsa).thumbprint(), expected);
}

fn document(keys: &[Value]) -> Vec<u8> {
    json!({ "keys": keys }).to_string().into_bytes()
}

#[test]
fn key_set_keeps_supported_keys_and_skips_unsupported_ones() {
    let mut encryption = TestKey::rsa().public_jwk("enc");
    encryption["use"] = json!("enc");
    let mut oaep = TestKey::rsa().public_jwk("oaep");
    oaep["alg"] = json!("RSA-OAEP");
    let set = KeySet::from_jwks_document(&document(&[
        TestKey::rsa().public_jwk("r1"),
        json!({"kty": "oct", "k": "c2VjcmV0", "kid": "h1"}),
        json!({"kty": "EC", "crv": "P-521", "x": "AA", "y": "AA", "kid": "p521"}),
        encryption,
        oaep,
        TestKey::ed25519(1).public_jwk("e1"),
    ]))
    .unwrap();
    assert_eq!(set.len(), 2);
    assert!(set.contains_kid(Some("r1")));
    assert!(set.contains_kid(Some("e1")));
    assert!(!set.contains_kid(Some("h1")));
}

#[test]
fn key_set_rejects_a_malformed_key_of_a_supported_type() {
    let mut broken = TestKey::ed25519(1).public_jwk("e1");
    broken["x"] = json!("%%%");
    assert_eq!(
        KeySet::from_jwks_document(&document(&[broken])).unwrap_err(),
        JwkError::InvalidBase64 { member: "x" }
    );
}

#[test]
fn key_set_rejects_documents_without_a_keys_array() {
    for text in [
        "not json",
        "[]",
        r#"{"keys": {}}"#,
        r#"{"other": []}"#,
        r#"{"keys": [1]}"#,
    ] {
        assert_eq!(
            KeySet::from_jwks_document(text.as_bytes()).unwrap_err(),
            if text.contains("[1]") {
                JwkError::NotAnObject
            } else {
                JwkError::NotAJwksDocument
            },
            "{text}"
        );
    }
}

#[test]
fn contains_kid_without_a_kid_asks_whether_the_set_has_any_key() {
    let empty = KeySet::from_jwks_document(&document(&[])).unwrap();
    assert!(empty.is_empty());
    assert!(!empty.contains_kid(None));
    assert!(TestKey::rsa().key_set("r1").contains_kid(None));
}

#[test]
fn select_finds_the_key_with_the_kid() {
    let set = KeySet::from_jwks_document(&document(&[
        TestKey::ed25519(1).public_jwk("a"),
        TestKey::ed25519(2).public_jwk("b"),
    ]))
    .unwrap();
    let selected = set.select(Some("b"), JwsAlgorithm::EdDsa).unwrap();
    assert_eq!(selected.kid(), Some("b"));
}

#[test]
fn select_rejects_an_unknown_kid() {
    let set = TestKey::ed25519(1).key_set("a");
    assert_eq!(
        set.select(Some("z"), JwsAlgorithm::EdDsa).unwrap_err(),
        KeySelectionError::UnknownKey {
            kid: Some("z".to_owned())
        }
    );
}

#[test]
fn select_without_a_kid_takes_the_only_compatible_key() {
    let set = KeySet::from_jwks_document(&document(&[
        TestKey::rsa().public_jwk("r1"),
        TestKey::ed25519(1).public_jwk("e1"),
    ]))
    .unwrap();
    assert_eq!(
        set.select(None, JwsAlgorithm::Rs256).unwrap().kid(),
        Some("r1")
    );
}

#[test]
fn select_without_a_kid_rejects_several_compatible_keys() {
    let set = KeySet::from_jwks_document(&document(&[
        TestKey::ed25519(1).public_jwk("a"),
        TestKey::ed25519(2).public_jwk("b"),
    ]))
    .unwrap();
    assert_eq!(
        set.select(None, JwsAlgorithm::EdDsa).unwrap_err(),
        KeySelectionError::AmbiguousKey { kid: None }
    );
}

#[test]
fn select_without_a_kid_in_an_empty_set_finds_no_key() {
    let empty = KeySet::from_jwks_document(&document(&[])).unwrap();
    assert_eq!(
        empty.select(None, JwsAlgorithm::EdDsa).unwrap_err(),
        KeySelectionError::UnknownKey { kid: None }
    );
}

#[test]
fn select_rejects_a_kid_shared_by_two_compatible_keys() {
    let set = KeySet::from_jwks_document(&document(&[
        TestKey::ed25519(1).public_jwk("a"),
        TestKey::ed25519(2).public_jwk("a"),
    ]))
    .unwrap();
    assert_eq!(
        set.select(Some("a"), JwsAlgorithm::EdDsa).unwrap_err(),
        KeySelectionError::AmbiguousKey {
            kid: Some("a".to_owned())
        }
    );
}

#[test]
fn select_rejects_a_key_whose_type_does_not_match_the_algorithm() {
    let set = TestKey::rsa().key_set("r1");
    assert_eq!(
        set.select(Some("r1"), JwsAlgorithm::Es256).unwrap_err(),
        KeySelectionError::Key(KeyAlgorithmError::KeyTypeMismatch {
            algorithm: JwsAlgorithm::Es256,
            key_type: KeyType::Rsa
        })
    );
}

#[test]
fn curve_point_is_the_raw_public_key_of_elliptic_curve_keys_only() {
    let ed25519 = TestKey::ed25519(1).public_jwk("k1");
    assert_eq!(
        key(&ed25519).curve_point(),
        Some(unb64(ed25519["x"].as_str().unwrap()))
    );
    let ec = TestKey::es256().public_jwk("e1");
    let mut point = vec![4];
    point.extend(unb64(ec["x"].as_str().unwrap()));
    point.extend(unb64(ec["y"].as_str().unwrap()));
    assert_eq!(key(&ec).curve_point(), Some(point));
    assert_eq!(key(&TestKey::rsa().public_jwk("r1")).curve_point(), None);
}

#[test]
fn key_algorithm_errors_name_the_key_type_and_the_algorithm() {
    let cases = [
        (
            KeyType::Rsa,
            JwsAlgorithm::Es256,
            "a RSA key cannot verify ES256",
        ),
        (
            KeyType::EcP256,
            JwsAlgorithm::Es384,
            "a EC P-256 key cannot verify ES384",
        ),
        (
            KeyType::EcP384,
            JwsAlgorithm::Es256,
            "a EC P-384 key cannot verify ES256",
        ),
        (
            KeyType::Ed25519,
            JwsAlgorithm::Rs256,
            "a OKP Ed25519 key cannot verify RS256",
        ),
    ];
    for (key_type, algorithm, message) in cases {
        assert_eq!(
            KeyAlgorithmError::KeyTypeMismatch {
                algorithm,
                key_type
            }
            .to_string(),
            message
        );
    }
    assert_eq!(
        KeyAlgorithmError::DeclaredAlgorithmMismatch {
            declared: JwsAlgorithm::Rs256,
            algorithm: JwsAlgorithm::Ps256
        }
        .to_string(),
        "the key is declared for RS256, not PS256"
    );
}
