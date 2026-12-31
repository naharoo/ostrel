use std::collections::BTreeMap;
use std::time::Duration;

use ostrel_config::{CelExpression, ConfigDuration, SigningAlgorithm, TokenIssuer};
use serde_json::{Value, json};

use super::*;
use crate::cel::{AttributeValue, Attributes, CelCompiler, CelLimits, CompileError};
use crate::client::{JwksCacheError, JwksRefreshPolicy};
use crate::jwt::{
    AlgorithmError, ClaimError, JwsAlgorithm, JwsError, JwsMalformation, SignatureError,
};
use crate::test_support::{FakeFetcher, TestKey, at, not_found, unsigned_token};

const NOW: u64 = 1_800_000_000;
const CORP: &str = "https://login.acme.com";
const GITHUB: &str = "https://token.actions.githubusercontent.com";

fn compiler() -> CelCompiler {
    CelCompiler::new(CelLimits::try_from(&ostrel_config::CelLimitsConfig::default()).unwrap())
}

fn policy() -> JwksRefreshPolicy {
    JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30)).unwrap()
}

fn mapping(entries: &[(&str, &str)]) -> BTreeMap<String, CelExpression> {
    entries
        .iter()
        .map(|(name, expression)| ((*name).to_owned(), CelExpression::new(*expression)))
        .collect()
}

fn corp() -> TokenIssuer {
    TokenIssuer {
        name: "corp".to_owned(),
        issuer: CORP.to_owned(),
        jwks_uri: None,
        audiences: vec!["ostrel-control".to_owned(), "ostrel-admin".to_owned()],
        algorithms: vec![SigningAlgorithm::EdDsa],
        clock_skew: ConfigDuration::from_secs(30),
        attributes: mapping(&[
            ("subject", "claims.sub"),
            ("email", "claims.email"),
            ("groups", "claims.groups"),
            ("admin", "claims.admin"),
            ("level", "claims.level"),
        ]),
        required_attributes: Vec::new(),
    }
}

fn github() -> TokenIssuer {
    TokenIssuer {
        name: "github".to_owned(),
        issuer: GITHUB.to_owned(),
        jwks_uri: None,
        audiences: vec!["ostrel-control".to_owned()],
        algorithms: vec![SigningAlgorithm::Es256],
        clock_skew: ConfigDuration::from_secs(30),
        attributes: mapping(&[("repository", "claims.repository")]),
        required_attributes: vec!["repository".to_owned()],
    }
}

fn corp_keys() -> FakeFetcher {
    FakeFetcher::answering(vec![Ok(TestKey::ed25519(7).key_set("corp-1"))])
}

fn github_keys() -> FakeFetcher {
    FakeFetcher::answering(vec![Ok(TestKey::es256().key_set("gh-1"))])
}

fn issuers_of(
    entries: Vec<(TokenIssuer, FakeFetcher)>,
) -> Result<TokenIssuers, TokenIssuersSetupError> {
    TokenIssuers::new(
        entries
            .into_iter()
            .map(|(issuer, keys)| (issuer, keys.fetch_key_set()))
            .collect(),
        &compiler(),
        policy(),
    )
}

fn issuers() -> TokenIssuers {
    issuers_of(vec![(corp(), corp_keys()), (github(), github_keys())]).unwrap()
}

fn corp_claims() -> Value {
    json!({
        "iss": CORP, "sub": "ann", "aud": "ostrel-control", "email": "ann@acme.com",
        "groups": ["ostrel-admins", "team-orders"], "admin": true, "level": 3,
        "iat": NOW, "exp": NOW + 600,
    })
}

fn corp_token(claims: &Value) -> BearerToken {
    BearerToken::new(TestKey::ed25519(7).sign(&json!({"alg": "EdDSA", "kid": "corp-1"}), claims))
}

fn with(member: &str, value: Value) -> Value {
    let mut claims = corp_claims();
    claims[member] = value;
    claims
}

fn without(member: &str) -> Value {
    let mut claims = corp_claims();
    claims.as_object_mut().unwrap().remove(member);
    claims
}

fn string(text: &str) -> AttributeValue {
    AttributeValue::String(text.to_owned())
}

fn attributes(entries: Vec<(&str, AttributeValue)>) -> Attributes {
    entries
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

async fn verify(token: &BearerToken) -> Result<Attributes, IssuedTokenError> {
    issuers().verify(token, at(NOW)).await
}

// Verification and attribute mapping.

#[tokio::test]
async fn a_valid_token_maps_its_claims_to_attributes_with_the_issuer_and_its_name() {
    assert_eq!(
        verify(&corp_token(&corp_claims())).await,
        Ok(attributes(vec![
            ("admin", AttributeValue::Bool(true)),
            ("email", string("ann@acme.com")),
            (
                "groups",
                AttributeValue::StringList(vec![
                    "ostrel-admins".to_owned(),
                    "team-orders".to_owned()
                ])
            ),
            ("issuer", string(CORP)),
            ("issuer_name", string("corp")),
            ("level", AttributeValue::Int(3)),
            ("subject", string("ann")),
        ]))
    );
}

#[tokio::test]
async fn the_issuer_is_chosen_by_the_token_iss_and_verified_with_its_own_keys() {
    let token = BearerToken::new(TestKey::es256().sign(
        &json!({"alg": "ES256", "kid": "gh-1"}),
        &json!({"iss": GITHUB, "aud": "ostrel-control", "repository": "acme/orders", "exp": NOW + 600}),
    ));

    assert_eq!(
        verify(&token).await,
        Ok(attributes(vec![
            ("issuer", string(GITHUB)),
            ("issuer_name", string("github")),
            ("repository", string("acme/orders")),
        ]))
    );
}

#[tokio::test]
async fn any_configured_audience_is_accepted() {
    assert_eq!(
        verify(&corp_token(&with("aud", json!(["other", "ostrel-admin"]))))
            .await
            .map(|attributes| attributes.get("subject").cloned()),
        Ok(Some(string("ann")))
    );
}

#[tokio::test]
async fn an_attribute_whose_expression_fails_is_absent() {
    let attributes = verify(&corp_token(&without("email"))).await.unwrap();

    assert_eq!(
        (attributes.get("email"), attributes.get("subject")),
        (None, Some(&string("ann")))
    );
}

#[tokio::test]
async fn a_missing_required_attribute_rejects_the_token() {
    let token = BearerToken::new(TestKey::es256().sign(
        &json!({"alg": "ES256", "kid": "gh-1"}),
        &json!({"iss": GITHUB, "aud": "ostrel-control", "exp": NOW + 600}),
    ));

    assert_eq!(
        verify(&token).await,
        Err(IssuedTokenError::MissingRequiredAttribute {
            attribute: "repository".to_owned(),
        })
    );
}

// Rejected tokens.

#[tokio::test]
async fn a_token_that_is_not_a_jws_is_malformed() {
    assert_eq!(
        verify(&BearerToken::new("not-a-token".to_owned())).await,
        Err(IssuedTokenError::Jws(JwsError::Malformed(
            JwsMalformation::PartCount { found: 1 }
        )))
    );
}

#[tokio::test]
async fn a_token_without_iss_is_rejected() {
    assert_eq!(
        verify(&corp_token(&without("iss"))).await,
        Err(IssuedTokenError::MissingIssuer)
    );
}

#[tokio::test]
async fn a_token_of_an_unknown_issuer_is_rejected() {
    assert_eq!(
        verify(&corp_token(&with("iss", json!("https://evil.example")))).await,
        Err(IssuedTokenError::UnknownIssuer {
            issuer: "https://evil.example".to_owned(),
        })
    );
}

#[tokio::test]
async fn an_algorithm_the_issuer_does_not_accept_is_rejected() {
    let token = BearerToken::new(
        TestKey::es256().sign(&json!({"alg": "ES256", "kid": "corp-1"}), &corp_claims()),
    );

    assert_eq!(
        verify(&token).await,
        Err(IssuedTokenError::Jws(JwsError::AlgorithmNotAccepted {
            algorithm: JwsAlgorithm::Es256,
        }))
    );
}

#[tokio::test]
async fn an_unsigned_token_is_rejected() {
    let token = BearerToken::new(unsigned_token(&json!({"alg": "none"}), &corp_claims()));

    assert_eq!(
        verify(&token).await,
        Err(IssuedTokenError::Jws(JwsError::Algorithm(
            AlgorithmError::None
        )))
    );
}

#[tokio::test]
async fn a_token_signed_by_another_key_is_rejected() {
    let token = BearerToken::new(
        TestKey::ed25519(8).sign(&json!({"alg": "EdDSA", "kid": "corp-1"}), &corp_claims()),
    );

    assert_eq!(
        verify(&token).await,
        Err(IssuedTokenError::Jws(JwsError::Signature(
            SignatureError::Invalid
        )))
    );
}

#[tokio::test]
async fn a_token_for_another_audience_is_rejected() {
    assert_eq!(
        verify(&corp_token(&with("aud", json!("ostrel-api")))).await,
        Err(IssuedTokenError::Claims(ClaimError::AudienceMismatch))
    );
}

#[tokio::test]
async fn an_expired_token_is_rejected() {
    assert_eq!(
        verify(&corp_token(&with("exp", json!(NOW - 31)))).await,
        Err(IssuedTokenError::Claims(ClaimError::Expired))
    );
}

#[tokio::test]
async fn a_token_whose_keys_cannot_be_fetched_is_rejected() {
    let issuers = issuers_of(vec![(
        corp(),
        FakeFetcher::answering(vec![Err(not_found())]),
    )])
    .unwrap();

    assert_eq!(
        issuers.verify(&corp_token(&corp_claims()), at(NOW)).await,
        Err(IssuedTokenError::Keys(JwksCacheError::Fetch(not_found())))
    );
}

#[test]
fn a_bearer_token_never_shows_in_debug_output() {
    assert_eq!(
        format!("{:?}", BearerToken::new("secret".to_owned())),
        "BearerToken(<redacted>)"
    );
}

#[test]
fn a_bearer_token_exposes_its_text() {
    assert_eq!(BearerToken::new("abc".to_owned()).expose(), "abc");
}

// Setup.

#[test]
fn two_entries_trusting_one_issuer_are_refused() {
    let mut again = corp();
    again.name = "corp-again".to_owned();

    assert_eq!(
        issuers_of(vec![(corp(), corp_keys()), (again, corp_keys())]).err(),
        Some(TokenIssuersSetupError::DuplicateIssuer {
            issuer: CORP.to_owned(),
        })
    );
}

#[test]
fn an_issuer_without_audiences_is_refused() {
    let mut corp = corp();
    corp.audiences.clear();

    assert_eq!(
        issuers_of(vec![(corp, corp_keys())]).err(),
        Some(TokenIssuersSetupError::NoAudiences {
            issuer_name: "corp".to_owned(),
        })
    );
}

#[test]
fn an_issuer_without_algorithms_is_refused() {
    let mut corp = corp();
    corp.algorithms.clear();

    assert_eq!(
        issuers_of(vec![(corp, corp_keys())]).err(),
        Some(TokenIssuersSetupError::NoAlgorithms {
            issuer_name: "corp".to_owned(),
        })
    );
}

#[test]
fn a_mapping_of_an_automatic_attribute_is_refused() {
    for reserved in ["issuer", "issuer_name"] {
        let mut corp = corp();
        corp.attributes = mapping(&[(reserved, "claims.iss")]);

        assert_eq!(
            issuers_of(vec![(corp, corp_keys())]).err(),
            Some(TokenIssuersSetupError::ReservedAttribute {
                issuer_name: "corp".to_owned(),
                attribute: reserved.to_owned(),
            })
        );
    }
}

#[test]
fn an_attribute_expression_that_does_not_compile_is_refused() {
    let mut corp = corp();
    corp.attributes = mapping(&[("subject", "user.sub")]);

    assert_eq!(
        issuers_of(vec![(corp, corp_keys())]).err(),
        Some(TokenIssuersSetupError::InvalidAttribute {
            issuer_name: "corp".to_owned(),
            attribute: "subject".to_owned(),
            source: CompileError::UnknownVariable {
                name: "user".to_owned(),
            },
        })
    );
}

#[test]
fn setup_error_messages_name_the_issuer_and_the_problem() {
    assert_eq!(
        [
            TokenIssuersSetupError::DuplicateIssuer {
                issuer: CORP.to_owned()
            }
            .to_string(),
            TokenIssuersSetupError::NoAudiences {
                issuer_name: "corp".to_owned()
            }
            .to_string(),
            TokenIssuersSetupError::NoAlgorithms {
                issuer_name: "corp".to_owned()
            }
            .to_string(),
            TokenIssuersSetupError::ReservedAttribute {
                issuer_name: "corp".to_owned(),
                attribute: "issuer".to_owned(),
            }
            .to_string(),
        ],
        [
            "two token issuers trust issuer `https://login.acme.com`",
            "token issuer `corp` lists no audiences, so it would accept no token",
            "token issuer `corp` lists no algorithms, so it would accept no token",
            "token issuer `corp` maps attribute `issuer`, which is set automatically",
        ]
    );
}

#[test]
fn an_unknown_issuer_is_named_escaped_and_cut_so_that_a_token_cannot_forge_or_flood_a_log_line() {
    let forged = IssuedTokenError::UnknownIssuer {
        issuer: "https://evil.example\nINFO ostrel: forged\u{1b}[31m".to_owned(),
    }
    .to_string();
    let flood = IssuedTokenError::UnknownIssuer {
        issuer: "i".repeat(10_000),
    }
    .to_string();

    assert_eq!(
        forged,
        r#"no token issuer trusts issuer "https://evil.example\nINFO ostrel: forged\u{1b}[31m""#
    );
    assert_eq!(
        flood,
        format!(r#"no token issuer trusts issuer "{}"…"#, "i".repeat(64))
    );
}

#[test]
fn issued_token_error_messages_say_why_the_token_is_refused() {
    assert_eq!(
        [
            IssuedTokenError::MissingIssuer.to_string(),
            IssuedTokenError::UnknownIssuer {
                issuer: "https://evil.example".to_owned(),
            }
            .to_string(),
            IssuedTokenError::MissingRequiredAttribute {
                attribute: "repository".to_owned(),
            }
            .to_string(),
        ],
        [
            "the token has no `iss`",
            "no token issuer trusts issuer \"https://evil.example\"",
            "the token maps to no `repository` attribute, which is required",
        ]
    );
}

// The cache of verified tokens.

fn cached_issuers(capacity: usize, fetcher: FakeFetcher) -> TokenIssuers {
    issuers_of(vec![(corp(), fetcher)])
        .unwrap()
        .with_verified_cache(capacity)
}

fn corp_token_kept_until(expires_at: u64, subject: &str) -> BearerToken {
    let mut claims = corp_claims();
    claims["exp"] = json!(expires_at);
    claims["sub"] = json!(subject);
    corp_token(&claims)
}

#[tokio::test]
async fn a_token_verified_is_not_verified_again_while_it_lives() {
    let issuers = cached_issuers(8, corp_keys());
    let token = corp_token(&corp_claims());

    let first = issuers.verify(&token, at(NOW)).await;
    let second = issuers.verify(&token, at(NOW + 1)).await;

    assert_eq!(
        (first.is_ok(), first, issuers.signature_checks()),
        (true, second, 1)
    );
}

#[tokio::test]
async fn a_token_is_verified_again_from_the_instant_it_expires() {
    let issuers = cached_issuers(8, corp_keys());
    let token = corp_token(&corp_claims());
    issuers.verify(&token, at(NOW)).await.unwrap();

    let _within_the_skew = issuers.verify(&token, at(NOW + 600)).await;

    assert_eq!(issuers.signature_checks(), 2);
}

#[tokio::test]
async fn a_full_cache_verifies_again_the_token_used_least_recently() {
    let issuers = cached_issuers(2, corp_keys());
    let [a, b, c] = ["a", "b", "c"].map(|who| corp_token_kept_until(NOW + 600, who));
    for token in [&a, &b, &c] {
        issuers.verify(token, at(NOW)).await.unwrap();
    }
    let before = issuers.signature_checks();

    issuers.verify(&c, at(NOW + 1)).await.unwrap();
    issuers.verify(&a, at(NOW + 1)).await.unwrap();

    assert_eq!(issuers.signature_checks() - before, 1);
}

#[tokio::test]
async fn a_rotation_of_the_keys_drops_what_was_verified_under_the_old_ones() {
    let fetcher = FakeFetcher::answering(vec![
        Ok(TestKey::ed25519(7).key_set("corp-1")),
        Ok(TestKey::ed25519(8).key_set("corp-1")),
    ]);
    let issuers = cached_issuers(8, fetcher);
    let token = corp_token(&corp_claims());
    issuers.verify(&token, at(NOW)).await.unwrap();
    for (_issuer, keys) in issuers.warmup_targets() {
        keys.refresh(at(NOW)).await.unwrap();
    }

    let after = issuers.verify(&token, at(NOW + 1)).await;

    assert_eq!((after.is_err(), issuers.signature_checks()), (true, 2));
}

#[tokio::test]
async fn tokens_that_fail_verification_take_no_place_and_push_no_token_out() {
    let issuers = cached_issuers(1, corp_keys());
    let good = corp_token(&corp_claims());
    issuers.verify(&good, at(NOW)).await.unwrap();
    let before = issuers.signature_checks();

    for forged in 0..20 {
        let mut claims = corp_claims();
        claims["sub"] = json!(format!("mallory-{forged}"));
        let token = BearerToken::new(
            TestKey::ed25519(9).sign(&json!({"alg": "EdDSA", "kid": "corp-1"}), &claims),
        );
        assert!(issuers.verify(&token, at(NOW)).await.is_err());
    }
    issuers.verify(&good, at(NOW + 1)).await.unwrap();

    assert_eq!(issuers.signature_checks() - before, 20);
}

#[tokio::test]
async fn a_refresh_between_the_reads_of_the_generation_neither_panics_nor_leaves_the_token_kept() {
    let issuers = cached_issuers(8, corp_keys());
    let token = corp_token(&corp_claims());
    let (_issuer, keys) = issuers.warmup_targets().remove(0);
    keys.warm(at(NOW)).await.unwrap();
    // The seam fires after the single read that confirms the keys.
    keys.change_keys_after_each_read_of_the_generation_from(1);
    let before = issuers.signature_checks();

    issuers.verify(&token, at(NOW)).await.unwrap();
    issuers.verify(&token, at(NOW + 1)).await.unwrap();

    assert_eq!(issuers.signature_checks() - before, 2);
}
