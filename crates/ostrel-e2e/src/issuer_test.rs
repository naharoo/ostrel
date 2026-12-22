use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};

use super::*;
use crate::config_options::{KeyStatus, SigningKey};

async fn served_key(issuer: &Issuer) -> Vec<u8> {
    let key_set: Value = reqwest::get(issuer.jwks_uri())
        .await
        .expect("the key set is served")
        .json()
        .await
        .expect("the key set is JSON");
    let key = &key_set["keys"][0];
    let coordinate = |name: &str| {
        BASE64URL
            .decode(key[name].as_str().expect("the coordinate is a string"))
            .expect("the coordinate is base64url")
    };
    [vec![UNCOMPRESSED_POINT], coordinate("x"), coordinate("y")].concat()
}

#[tokio::test]
async fn a_token_verifies_against_the_key_set_the_issuer_serves() {
    let issuer = Issuer::start().await.expect("the issuer starts");
    let token = issuer.token("e2e-admin").expect("the issuer signs");

    let parts: Vec<&str> = token.split('.').collect();
    let [header, claims, signature] = parts.as_slice() else {
        panic!("a token has three parts: {token}");
    };
    let verified = UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, served_key(&issuer).await)
        .verify(
            format!("{header}.{claims}").as_bytes(),
            &BASE64URL
                .decode(signature)
                .expect("the signature is base64url"),
        );

    assert!(verified.is_ok(), "{verified:?}");
}

#[tokio::test]
async fn a_token_names_the_issuer_the_audience_and_the_subject() {
    let issuer = Issuer::start().await.expect("the issuer starts");
    let token = issuer.token("e2e-admin").expect("the issuer signs");

    let claims = token.split('.').nth(1).expect("a token has claims");
    let claims: Value = serde_json::from_slice(&BASE64URL.decode(claims).expect("base64url"))
        .expect("the claims are JSON");

    assert_eq!(claims["iss"], issuer.issuer());
    assert_eq!(claims["aud"], CONTROL_AUDIENCE);
    assert_eq!(claims["sub"], "e2e-admin");
}

#[tokio::test]
async fn a_token_expires_after_the_lifetime_it_was_given() {
    let issuer = Issuer::start().await.expect("the issuer starts");
    let token = issuer
        .token_valid_for("e2e-admin", Duration::from_secs(90))
        .expect("the issuer signs");

    let claims = token.split('.').nth(1).expect("a token has claims");
    let claims: Value = serde_json::from_slice(&BASE64URL.decode(claims).expect("base64url"))
        .expect("the claims are JSON");

    assert_eq!(
        claims["exp"].as_u64().expect("exp is a number") - claims["iat"].as_u64().expect("iat"),
        90
    );
}

#[test]
fn a_public_key_that_is_not_an_uncompressed_point_is_refused() {
    let refused = key_set(&[0x02; 33], Vec::new());

    assert!(
        matches!(refused, Err(IssuerError::Key(ref why)) if why == "the public key is not an uncompressed P-256 point"),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_token_for_an_audience_names_the_audience_and_the_lifetime_it_was_given() {
    let issuer = Issuer::start().await.expect("the issuer starts");
    let token = issuer
        .token_for("e2e-federated", "e2e-audience", Duration::from_secs(90))
        .expect("the issuer signs");

    let claims = token.split('.').nth(1).expect("a token has claims");
    let claims: Value = serde_json::from_slice(&BASE64URL.decode(claims).expect("base64url"))
        .expect("the claims are JSON");

    assert_eq!(claims["aud"], "e2e-audience");
    assert_eq!(claims["sub"], "e2e-federated");
    assert_eq!(
        claims["exp"].as_u64().expect("exp") - claims["iat"].as_u64().expect("iat"),
        90
    );
}

#[tokio::test]
async fn a_minted_token_carries_exactly_the_claims_it_was_given_and_verifies() {
    let issuer = Issuer::start().await.expect("the issuer starts");
    let token = issuer
        .mint(&json!({"iss": "https://elsewhere.test", "sub": "u-1", "tenant": "t-1", "exp": 5}))
        .expect("the issuer signs");

    let parts: Vec<&str> = token.split('.').collect();
    let [header, claims, signature] = parts.as_slice() else {
        panic!("a token has three parts: {token}");
    };
    let decoded: Value = serde_json::from_slice(&BASE64URL.decode(claims).expect("base64url"))
        .expect("the claims are JSON");
    let verified = UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, served_key(&issuer).await)
        .verify(
            format!("{header}.{claims}").as_bytes(),
            &BASE64URL.decode(signature).expect("base64url"),
        );

    assert_eq!(
        decoded,
        json!({"iss": "https://elsewhere.test", "sub": "u-1", "tenant": "t-1", "exp": 5})
    );
    assert!(verified.is_ok(), "{verified:?}");
}

#[tokio::test]
async fn a_token_issued_at_a_time_carries_that_time_and_expires_a_lifetime_after_it() {
    let issuer = Issuer::start().await.expect("the issuer starts");
    let token = issuer
        .token_issued_at("e2e-admin", 1_000_000, Duration::from_secs(90))
        .expect("the issuer signs");

    let claims = token.split('.').nth(1).expect("a token has claims");
    let claims: Value = serde_json::from_slice(&BASE64URL.decode(claims).expect("base64url"))
        .expect("the claims are JSON");

    assert_eq!(claims["aud"], CONTROL_AUDIENCE);
    assert_eq!(claims["sub"], "e2e-admin");
    assert_eq!(claims["iat"], 1_000_000);
    assert_eq!(claims["exp"], 1_000_090);
}

#[tokio::test]
async fn the_entries_it_is_asked_to_serve_are_in_the_key_set_beside_its_own() {
    let own = SigningKey::first(KeyStatus::Active);
    let issuer = Issuer::start_serving(vec![own.public_jwk()])
        .await
        .expect("the issuer starts");

    let served: Value = reqwest::get(issuer.jwks_uri())
        .await
        .expect("the key set is served")
        .json()
        .await
        .expect("the key set is JSON");

    let kids: Vec<&str> = served["keys"]
        .as_array()
        .expect("keys")
        .iter()
        .filter_map(|key| key["kid"].as_str())
        .collect();
    assert_eq!(kids, ["e2e-issuer", own.kid.as_str()]);
    assert!(served["keys"][1].get("d").is_none(), "{served}");
}
