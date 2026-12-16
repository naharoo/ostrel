use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::{
    ECDSA_P256_SHA256_FIXED, ED25519, Ed25519KeyPair, KeyPair, RSA_PKCS1_2048_8192_SHA256,
    RsaPublicKeyComponents, UnparsedPublicKey,
};
use serde_json::{Value, json};

use super::*;

const P256_D: &str = "vl_hWlSc_IQjocmMpRu2DpJPG07SjqFxpVwyKxMoWnc";
const P256_X: &str = "ZB0md2npgeeb7K35D6Oy_KQGIJm8n0O-dSN17ECY1g4";
const P256_Y: &str = "mDLYHogWVoDB_F8kP7DS6-JQULUDP_NCVWruFsZKxdw";
const RSA_N: &str = "qx1b-pdAig8QijjcDH8Z0n0CdWgcXcUbKn3T24o-hBxaF52I3o1JyXp40tTFiAfQ1fAXbhRo5IyuHTAMY2nuEJ1eeSau4cSzfxsT9hwfmlRwD4ikpcpfSEdP6_il0lRHy7_nZ2-5vLF2sTXxQJeoHESCv98uE9z5_0JrwRJux9uGC8m60KI498H2RjVMnGPQARv2RaSPHdK7K-e84OBdZMPQTcwcVMGczYugD0PFr4-Vo-VkEMkKKlqLRAHzHNQYzeEZUadtdDJi5YsW8XcRqeSTAlIQvz1EYUrwXvAUznOtWZN27SwYYBA0gq5srdz_OX90CSX5SyVGZkJRNVPfoQ";
const RSA_D: &str = "Ou5FD6QIp6NxjFDxw-IAGCRSdPHSlx67cOJd1MWjKyeChZCNIyxgpaFmvCFoGCWs8AkcYJ5p05B5pHa4RYKlaRZxg2Llpr5yHQvLz5426hU7dLYYEjsEnqVkqn17SlkZUtv4C4EIZCpwGK7ds-OnE3kq2H655UBc3uLWrms1OOHa3M7oX-7y8AvTU1n_sPVB34h9m6oFBE5PXWNp-GYzFRaLY8gBjow59sLIvAjgpQz5KL_KArAhBeGoXEZmPPVof_ro0g8iDX9miokFClRuAPsmouWg1qZMRFhQGW04Zvy3iPT2g6sJ_O9PTHmPsqKmJ7AjeV9xQuQ2BBUf6CiUyw";
const RSA_P: &str = "2c8MJB-9ZDp8It4BVWcG6GcHyvuCW3xahsC8G1pUUKf9ZbHKpyOPFBILbumStCqVtlXly2Tn_t_7suk3Ovb6CcfreeGTuWnLC0YppiSdhuuBrkq7nVz7pr99jFGbGcwdEb0Ub7LpBPcHkA2-_89aVzK8J-7l7SR1qynmcjDGQL8";
const RSA_Q: &str = "yR5RUETSQ-YlrvCSnbxWDNuavMwjC2yq78jU29gENasUaV6Q401ROGyBQhmq6cnT6cEIMNsstK5Zq5rIJnD_hccc9zLf8RPRehHXE2d8CdcVD8h3teiXnRGol3DoUuRh0cS-gWHLdueapf2MZl-e7eQKfCjTbsMuSfWqsbU_l58";
const RSA_DP: &str = "gxcOY5-GyZA5rnKXsuLzUWTRV-XQK2fIxFmz3XKcVH8HD_HV2oqYTqgdoX-LAEyxFrDUQXpV9xyvzJp411BWZRSiMRUHaAy4W-y6nHhlJxMPVes8yBVykIWn9pAXHYuv40E9z4yKmqZjMtxTHHucD-dFP3OVhwjumTn6rLeWWtk";
const RSA_DQ: &str = "qlUcBwCSmGEGT1h-xErrEi63qei2UYmyaCzOYndccVu4iNlHmssz27bB7oqwnxqJeLM8zawC---iEF2h4DTZpKKTXKVg1tuzEVCkuFFv0yGvO9PL12vrZGK9R62fhfzZAAFCW2_JE6Zp6uWHkHixsMbvPmKRV4DE5mzDKYjZF_8";
const RSA_QI: &str = "azO9nK7cF6mleKDOMaItigmJDwkCw6qUW0CG1hn8dcvnuYZIakJHm9FfGPyOolRt6NuVXvvjhWbNoJezk4IfYOL_1W7_gzUSW2PqUKfpoMnZlEzx9SQbyC_1du8N3yn7sk650dtL0MQbfgojGfAoABNOT96VBNQnmycXOpeRSOw";

const TOKEN_ENDPOINT: &str = "https://ostrel.internal.acme.com/oauth2/token";
const NOW: u64 = 1_800_000_000;

fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

fn decoded(text: &str) -> Vec<u8> {
    URL_SAFE_NO_PAD.decode(text).expect("the test's own base64")
}

fn ed25519_pair() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[9; 32]).expect("a seed of 32 bytes is a key")
}

fn ed25519_jwk() -> Value {
    json!({
        "kty": "OKP", "crv": "Ed25519", "kid": "ed-1",
        "x": URL_SAFE_NO_PAD.encode(ed25519_pair().public_key().as_ref()),
        "d": URL_SAFE_NO_PAD.encode([9u8; 32]),
    })
}

fn es256_jwk() -> Value {
    json!({"kty": "EC", "crv": "P-256", "kid": "ec-1", "x": P256_X, "y": P256_Y, "d": P256_D})
}

fn rsa_jwk() -> Value {
    json!({
        "kty": "RSA", "kid": "rsa-1", "n": RSA_N, "e": "AQAB", "d": RSA_D, "p": RSA_P, "q": RSA_Q,
        "dp": RSA_DP, "dq": RSA_DQ, "qi": RSA_QI,
    })
}

fn key(jwk: &Value) -> PrivateKey {
    PrivateKey::from_jwk(&jwk.to_string()).expect("the test's own key is usable")
}

fn client() -> ClientId {
    "partner-gateway".parse().expect("the test's own client id")
}

fn endpoint() -> Endpoint {
    TOKEN_ENDPOINT.parse().expect("the test's own endpoint")
}

/// The three parts of a compact JWS: its header and claims decoded, and the input and signature it was signed over.
struct Jws {
    header: Value,
    claims: Value,
    input: String,
    signature: Vec<u8>,
}

fn parts(assertion: &str) -> Jws {
    let [header, claims, signature]: [&str; 3] = assertion
        .split('.')
        .collect::<Vec<_>>()
        .try_into()
        .expect("a compact JWS has three parts");
    Jws {
        header: serde_json::from_slice(&decoded(header)).expect("a JSON header"),
        claims: serde_json::from_slice(&decoded(claims)).expect("JSON claims"),
        input: format!("{header}.{claims}"),
        signature: decoded(signature),
    }
}

fn signed(key: &PrivateKey, jti: &str) -> Jws {
    parts(&key.assertion(&client(), &endpoint(), at(NOW), jti))
}

#[test]
fn an_ed25519_key_signs_an_assertion_its_public_key_verifies() {
    let jws = signed(&key(&ed25519_jwk()), "jti-1");

    assert_eq!(jws.header, json!({"alg": "EdDSA", "kid": "ed-1"}));
    UnparsedPublicKey::new(&ED25519, ed25519_pair().public_key().as_ref())
        .verify(jws.input.as_bytes(), &jws.signature)
        .expect("the signature verifies");
}

#[test]
fn an_es256_key_signs_an_assertion_its_public_key_verifies() {
    let jws = signed(&key(&es256_jwk()), "jti-1");

    assert_eq!(jws.header, json!({"alg": "ES256", "kid": "ec-1"}));
    let point = [&[4u8][..], &decoded(P256_X), &decoded(P256_Y)].concat();
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, point)
        .verify(jws.input.as_bytes(), &jws.signature)
        .expect("the signature verifies");
}

#[test]
fn an_rsa_key_signs_an_rs256_assertion_its_public_key_verifies() {
    let jws = signed(&key(&rsa_jwk()), "jti-1");

    assert_eq!(jws.header, json!({"alg": "RS256", "kid": "rsa-1"}));
    RsaPublicKeyComponents {
        n: decoded(RSA_N),
        e: decoded("AQAB"),
    }
    .verify(
        &RSA_PKCS1_2048_8192_SHA256,
        jws.input.as_bytes(),
        &jws.signature,
    )
    .expect("the signature verifies");
}

#[test]
fn the_claims_name_the_client_as_issuer_and_subject_the_token_endpoint_a_minute_ahead_and_the_jti()
{
    let jws = signed(&key(&ed25519_jwk()), "jti-7");

    assert_eq!(
        jws.claims,
        json!({
            "iss": "partner-gateway", "sub": "partner-gateway", "aud": TOKEN_ENDPOINT,
            "exp": NOW + 60, "jti": "jti-7",
        })
    );
}

#[test]
fn a_key_without_a_kid_signs_an_assertion_without_one() {
    let mut jwk = ed25519_jwk();
    jwk.as_object_mut().expect("an object").remove("kid");

    assert_eq!(signed(&key(&jwk), "jti-1").header, json!({"alg": "EdDSA"}));
}

#[test]
fn a_key_id_given_beside_the_key_wins_over_the_kid_of_the_jwk() {
    let key = key(&ed25519_jwk()).with_key_id("rotated-2".to_owned());

    assert_eq!(
        signed(&key, "jti-1").header,
        json!({"alg": "EdDSA", "kid": "rotated-2"})
    );
}

#[test]
fn a_key_prints_nothing_of_itself() {
    let printed = format!("{:?}", key(&ed25519_jwk()));

    assert_eq!(printed, "PrivateKey(<redacted>)");
}

fn refused(jwk: &str) -> PrivateKeyError {
    PrivateKey::from_jwk(jwk).expect_err("the key is refused")
}

fn without(jwk: Value, member: &str) -> String {
    let mut jwk = jwk;
    jwk.as_object_mut().expect("an object").remove(member);
    jwk.to_string()
}

fn with(jwk: Value, member: &str, value: Value) -> String {
    let mut jwk = jwk;
    jwk[member] = value;
    jwk.to_string()
}

#[test]
fn text_that_is_no_json_is_refused() {
    assert_eq!(refused("not json"), PrivateKeyError::NotJson);
}

#[test]
fn json_that_is_no_object_is_refused() {
    assert_eq!(refused("[]"), PrivateKeyError::NotJson);
}

#[test]
fn a_jwk_without_a_key_type_is_refused() {
    assert_eq!(
        refused(&without(ed25519_jwk(), "kty")),
        PrivateKeyError::MissingMember { member: "kty" }
    );
}

#[test]
fn a_symmetric_key_is_refused() {
    assert_eq!(
        refused(&json!({"kty": "oct", "k": "c2VjcmV0"}).to_string()),
        PrivateKeyError::UnsupportedKeyType {
            kty: "oct".to_owned()
        }
    );
}

#[test]
fn an_okp_key_of_another_curve_is_refused() {
    assert_eq!(
        refused(&with(ed25519_jwk(), "crv", json!("X25519"))),
        PrivateKeyError::UnsupportedCurve {
            crv: "X25519".to_owned()
        }
    );
}

#[test]
fn an_ec_key_of_another_curve_is_refused() {
    assert_eq!(
        refused(&with(es256_jwk(), "crv", json!("P-384"))),
        PrivateKeyError::UnsupportedCurve {
            crv: "P-384".to_owned()
        }
    );
}

#[test]
fn a_public_jwk_is_refused_for_want_of_its_private_part() {
    assert_eq!(
        refused(&without(ed25519_jwk(), "d")),
        PrivateKeyError::MissingMember { member: "d" }
    );
    assert_eq!(
        refused(&without(es256_jwk(), "d")),
        PrivateKeyError::MissingMember { member: "d" }
    );
    assert_eq!(
        refused(&without(rsa_jwk(), "d")),
        PrivateKeyError::MissingMember { member: "d" }
    );
}

#[test]
fn an_ec_key_without_a_coordinate_is_refused() {
    assert_eq!(
        refused(&without(es256_jwk(), "y")),
        PrivateKeyError::MissingMember { member: "y" }
    );
}

#[test]
fn every_prime_member_of_an_rsa_key_is_required() {
    for member in ["n", "e", "p", "q", "dp", "dq", "qi"] {
        assert_eq!(
            refused(&without(rsa_jwk(), member)),
            PrivateKeyError::MissingMember { member },
            "without {member}"
        );
    }
}

#[test]
fn a_member_that_is_no_base64url_is_refused() {
    assert_eq!(
        refused(&with(ed25519_jwk(), "d", json!("not base64!"))),
        PrivateKeyError::NotBase64 { member: "d" }
    );
}

#[test]
fn a_member_that_is_no_string_is_refused() {
    assert_eq!(
        refused(&with(ed25519_jwk(), "d", json!(7))),
        PrivateKeyError::NotBase64 { member: "d" }
    );
}

#[test]
fn an_ed25519_private_part_that_does_not_belong_to_its_public_part_is_refused() {
    let other = URL_SAFE_NO_PAD.encode([10u8; 32]);

    assert_eq!(
        refused(&with(ed25519_jwk(), "d", json!(other))),
        PrivateKeyError::KeyRejected
    );
}

#[test]
fn an_es256_private_part_that_does_not_belong_to_its_public_part_is_refused() {
    assert_eq!(
        refused(&with(es256_jwk(), "x", json!(P256_Y))),
        PrivateKeyError::KeyRejected
    );
}

#[test]
fn an_rsa_key_whose_parts_do_not_fit_together_is_refused() {
    assert_eq!(
        refused(&with(rsa_jwk(), "qi", json!(RSA_P))),
        PrivateKeyError::KeyRejected
    );
}

#[test]
fn an_error_never_quotes_the_key() {
    let error = refused(&with(ed25519_jwk(), "d", json!("not base64!"))).to_string();

    assert!(!error.contains("not base64!"), "{error}");
}
