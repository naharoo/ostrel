use std::time::Duration;

use ostrel_config::{CelExpression, ConfigDuration, SigningAlgorithm, TokenIssuer};
use serde_json::{Value, json};

use super::*;
use crate::cel::{AttributeValue, Attributes, CelCompiler, CelLimits};
use crate::client::JwksRefreshPolicy;
use crate::jwt::{JwsError, JwsMalformation};
use crate::test_support::{FakeFetcher, TestKey, at, unsigned_token};

const NOW: u64 = 1_800_000_000;
const IDP: &str = "https://idp.acme.com";

fn issuer() -> TokenIssuer {
    TokenIssuer {
        name: "idp".to_owned(),
        issuer: IDP.to_owned(),
        jwks_uri: None,
        audiences: vec!["ostrel-api".to_owned()],
        algorithms: vec![SigningAlgorithm::EdDsa],
        clock_skew: ConfigDuration::from_secs(30),
        attributes: [
            ("subject".to_owned(), CelExpression::new("claims.sub")),
            ("tenant".to_owned(), CelExpression::new("claims.tenant")),
        ]
        .into(),
        required_attributes: vec!["subject".to_owned()],
    }
}

fn trusted() -> TokenIssuers {
    let keys = FakeFetcher::answering(vec![Ok(TestKey::ed25519(7).key_set("idp-1"))]);
    TokenIssuers::new(
        vec![(issuer(), keys.fetch_key_set())],
        &CelCompiler::new(CelLimits::try_from(&ostrel_config::CelLimitsConfig::default()).unwrap()),
        JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30)).unwrap(),
    )
    .unwrap()
}

fn claims() -> Value {
    json!({
        "iss": IDP, "sub": "ann", "aud": "ostrel-api", "tenant": "globex",
        "iat": NOW, "exp": NOW + 600,
    })
}

fn signed(claims: &Value) -> BearerToken {
    BearerToken::new(TestKey::ed25519(7).sign(&json!({"alg": "EdDSA", "kid": "idp-1"}), claims))
}

fn unsigned(claims: &Value) -> BearerToken {
    BearerToken::new(unsigned_token(&json!({"alg": "none"}), claims))
}

fn dev_user(subject: &str) -> Attributes {
    [
        (
            "subject".to_owned(),
            AttributeValue::String(subject.to_owned()),
        ),
        (
            "issuer".to_owned(),
            AttributeValue::String(UNVERIFIED_ISSUER.to_owned()),
        ),
    ]
    .into_iter()
    .collect()
}

// A verified user auth.

#[tokio::test]
async fn a_verified_user_auth_maps_a_valid_token_as_its_issuers_do() {
    let issuers = trusted();
    let auth = UserAuth::verified(Some(trusted()));
    let token = signed(&claims());

    assert_eq!(
        auth.attributes(&token, at(NOW)).await,
        issuers.verify(&token, at(NOW)).await
    );
    assert_eq!(
        auth.attributes(&token, at(NOW))
            .await
            .unwrap()
            .get("tenant"),
        Some(&AttributeValue::String("globex".to_owned()))
    );
}

#[tokio::test]
async fn a_verified_user_auth_without_issuers_refuses_every_token_as_from_an_unknown_issuer() {
    let auth = UserAuth::verified(None);

    assert_eq!(
        auth.attributes(&signed(&claims()), at(NOW)).await,
        Err(IssuedTokenError::UnknownIssuer {
            issuer: IDP.to_owned()
        })
    );
}

#[tokio::test]
async fn a_verified_user_auth_refuses_a_token_that_carries_no_signature() {
    let auth = UserAuth::verified(Some(trusted()));

    let refused = auth.attributes(&unsigned(&claims()), at(NOW)).await;

    assert!(
        matches!(refused, Err(IssuedTokenError::Jws(_))),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_verified_user_auth_refuses_an_expired_token() {
    let auth = UserAuth::verified(Some(trusted()));
    let expired = signed(&json!({
        "iss": IDP, "sub": "ann", "aud": "ostrel-api", "iat": NOW - 3600, "exp": NOW - 1800,
    }));

    assert_eq!(
        auth.attributes(&expired, at(NOW)).await,
        Err(IssuedTokenError::Claims(crate::jwt::ClaimError::Expired))
    );
}

#[test]
fn a_verified_user_auth_names_the_key_sets_of_its_issuers_for_the_warmup() {
    let names: Vec<String> = UserAuth::verified(Some(trusted()))
        .warmup_targets()
        .into_iter()
        .map(|(name, _keys)| name)
        .collect();

    assert_eq!(names, [IDP.to_owned()]);
}

#[test]
fn a_verified_user_auth_without_issuers_warms_nothing() {
    assert_eq!(UserAuth::verified(None).warmup_targets().len(), 0);
}

// The unverified path of a dev node.

#[tokio::test]
async fn an_unverified_path_takes_the_subject_from_sub_of_a_token_nobody_signed() {
    let auth = UserAuth::unverified_claims(None);

    assert_eq!(
        auth.attributes(&unsigned(&claims()), at(NOW)).await,
        Ok(dev_user("ann"))
    );
}

#[tokio::test]
async fn an_unverified_path_reads_a_token_whose_signature_is_wrong() {
    let auth = UserAuth::unverified_claims(None);
    let genuine = signed(&claims());
    let (signing_input, _signature) = genuine.expose().rsplit_once('.').unwrap();
    let token = BearerToken::new(format!("{signing_input}.AAAA"));

    assert_eq!(auth.attributes(&token, at(NOW)).await, Ok(dev_user("ann")));
}

#[tokio::test]
async fn an_unverified_path_reads_an_expired_token_from_an_issuer_nobody_trusts() {
    let auth = UserAuth::unverified_claims(None);
    let old = unsigned(&json!({"iss": "https://nobody", "sub": "bob", "exp": 1}));

    assert_eq!(auth.attributes(&old, at(NOW)).await, Ok(dev_user("bob")));
}

#[tokio::test]
async fn an_unverified_path_maps_the_subject_and_the_fixed_issuer_and_nothing_else() {
    let auth = UserAuth::unverified_claims(None);

    let attributes = auth
        .attributes(&unsigned(&claims()), at(NOW))
        .await
        .unwrap();

    assert_eq!(attributes.iter().count(), 2);
    assert_eq!(attributes.get("tenant"), None);
    assert_eq!(
        attributes.get("issuer"),
        Some(&AttributeValue::String(UNVERIFIED_ISSUER.to_owned()))
    );
}

#[tokio::test]
async fn an_unverified_path_gives_the_fixed_issuer_whatever_issuer_the_token_names() {
    let auth = UserAuth::unverified_claims(None);

    for iss in [json!(IDP), json!("https://nobody"), json!(7)] {
        let attributes = auth
            .attributes(&unsigned(&json!({"iss": iss, "sub": "ann"})), at(NOW))
            .await
            .unwrap();

        assert_eq!(attributes, dev_user("ann"), "{iss}");
    }
}

#[tokio::test]
async fn an_unverified_path_gives_no_subject_to_a_token_without_a_string_sub() {
    let auth = UserAuth::unverified_claims(None);

    for claims in [json!({"iss": IDP}), json!({"iss": IDP, "sub": 42})] {
        assert_eq!(
            auth.attributes(&unsigned(&claims), at(NOW)).await,
            Ok(Attributes::default()),
            "{claims}"
        );
    }
}

#[tokio::test]
async fn an_unverified_path_still_refuses_what_is_not_a_token() {
    let auth = UserAuth::unverified_claims(None);

    assert_eq!(
        auth.attributes(&BearerToken::new("not-a-jwt".to_owned()), at(NOW))
            .await,
        Err(IssuedTokenError::Jws(JwsError::Malformed(
            JwsMalformation::PartCount { found: 1 }
        )))
    );
}

#[test]
fn an_unverified_path_warms_nothing() {
    assert_eq!(UserAuth::unverified_claims(None).warmup_targets().len(), 0);
}

// The unverified path of a dev node whose config names issuers: their mappings apply, their checks do not.

fn configured_dev_user_auth() -> UserAuth {
    UserAuth::unverified_claims(Some(trusted()))
}

#[tokio::test]
async fn an_unverified_path_applies_the_mapping_of_the_configured_issuer_the_token_names() {
    let issuers = trusted();

    let attributes = configured_dev_user_auth()
        .attributes(&unsigned(&claims()), at(NOW))
        .await;

    assert_eq!(
        attributes,
        issuers.verify(&signed(&claims()), at(NOW)).await,
        "the user a dev node reads is the one production verifies"
    );
    assert_eq!(
        attributes.unwrap().get("tenant"),
        Some(&AttributeValue::String("globex".to_owned()))
    );
}

#[tokio::test]
async fn an_unverified_path_maps_an_expired_token_of_a_configured_issuer_whose_audience_is_not_its_own()
 {
    let old = unsigned(&json!({
        "iss": IDP, "sub": "ann", "aud": "someone-else", "tenant": "globex", "exp": 1,
    }));

    let attributes = configured_dev_user_auth()
        .attributes(&old, at(NOW))
        .await
        .unwrap();

    assert_eq!(
        attributes.get("tenant"),
        Some(&AttributeValue::String("globex".to_owned()))
    );
    assert_eq!(
        attributes.get("issuer_name"),
        Some(&AttributeValue::String("idp".to_owned()))
    );
}

#[tokio::test]
async fn an_unverified_path_refuses_a_token_of_a_configured_issuer_that_maps_no_required_attribute()
{
    let without_subject = unsigned(&json!({"iss": IDP, "tenant": "globex"}));

    assert_eq!(
        configured_dev_user_auth()
            .attributes(&without_subject, at(NOW))
            .await,
        Err(IssuedTokenError::MissingRequiredAttribute {
            attribute: "subject".to_owned()
        })
    );
}

#[tokio::test]
async fn an_unverified_path_with_configured_issuers_gives_the_fixed_mapping_to_a_token_none_of_them_names()
 {
    let auth = configured_dev_user_auth();

    for claims in [
        json!({"iss": "https://nobody", "sub": "bob"}),
        json!({"sub": "bob"}),
        json!({"iss": 7, "sub": "bob"}),
    ] {
        assert_eq!(
            auth.attributes(&unsigned(&claims), at(NOW)).await,
            Ok(dev_user("bob")),
            "{claims}"
        );
    }
}

#[test]
fn an_unverified_path_with_configured_issuers_still_warms_nothing() {
    assert_eq!(configured_dev_user_auth().warmup_targets().len(), 0);
}
