use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Value, json};

use super::*;
use crate::cel::ClientIdentity;
use crate::client::{ClientLookupError, ClientRegistry, SigningKeySet};
use crate::jwt::{
    AlgorithmError, ClaimError, JwsAlgorithm, JwsError, JwsMalformation, KeySelectionError,
};
use crate::test_support::{
    FAILING_RANDOM, TestKey, at, client, client_auth_config, decode_part, object, registry,
    unsigned_token,
};

const NOW: u64 = 1_800_000_000;
const ISSUER: &str = "https://ostrel.internal.acme.com";
const AUDIENCE: &str = "ostrel-prod";

fn keys(entries: &Value) -> SigningKeySet {
    SigningKeySet::from_json(json!({ "keys": entries }).to_string().as_bytes()).unwrap()
}

fn first_keys() -> SigningKeySet {
    keys(&json!([{"kid": "sk-1", "status": "active", "jwk": TestKey::ed25519_private_jwk(1)}]))
}

fn settings() -> AccessTokenSettings {
    AccessTokenSettings::new(
        ISSUER.to_owned(),
        AUDIENCE.to_owned(),
        Duration::from_mins(15),
    )
    .unwrap()
}

fn tokens() -> AccessTokens {
    AccessTokens::new(settings(), first_keys())
}

fn labelled(id: &str, team: &str) -> ostrel_config::ClientEntry {
    let mut entry = client(id);
    entry.labels = BTreeMap::from([("team".to_owned(), team.to_owned())]);
    entry
}

fn billing_registry() -> ClientRegistry {
    registry(vec![labelled("billing-worker", "payments")])
}

fn issue_at(
    tokens: &AccessTokens,
    registry: &ClientRegistry,
    now: SystemTime,
) -> IssuedAccessToken {
    tokens
        .issue(registry.get("billing-worker").unwrap(), now)
        .unwrap()
}

fn issue() -> IssuedAccessToken {
    issue_at(&tokens(), &billing_registry(), at(NOW))
}

fn claims() -> Value {
    json!({
        "iss": ISSUER, "sub": "billing-worker", "client_id": "billing-worker", "aud": AUDIENCE,
        "iat": NOW, "nbf": NOW, "exp": NOW + 900, "jti": "j1", "ostrel_labels": {}
    })
}

#[test]
fn a_random_source_that_fails_is_reported() {
    let registry = billing_registry();

    assert_eq!(
        tokens()
            .issue_with(
                &FAILING_RANDOM,
                registry.get("billing-worker").unwrap(),
                at(NOW)
            )
            .unwrap_err(),
        IssueError::Signing
    );
}

fn signed(token_type: Option<&str>, claims: &Value) -> String {
    first_keys()
        .sign(token_type, &object(claims.clone()))
        .unwrap()
}

#[test]
fn settings_reject_a_zero_token_ttl() {
    assert_eq!(
        AccessTokenSettings::new(ISSUER.to_owned(), AUDIENCE.to_owned(), Duration::ZERO)
            .unwrap_err(),
        AccessTokenSettingsError::ZeroTokenTtl
    );
}

#[test]
fn settings_reject_a_token_ttl_with_a_fraction_of_a_second() {
    assert_eq!(
        AccessTokenSettings::new(
            ISSUER.to_owned(),
            AUDIENCE.to_owned(),
            Duration::from_millis(1500)
        )
        .unwrap_err(),
        AccessTokenSettingsError::TokenTtlNotWholeSeconds {
            token_ttl: Duration::from_millis(1500)
        }
    );
}

#[test]
fn settings_from_config_default_the_audience_to_the_cluster_name() {
    let mut config = client_auth_config(Vec::new());
    config.audience = None;
    assert_eq!(
        AccessTokenSettings::from_config(&config, "prod-eu"),
        AccessTokenSettings::new(
            ISSUER.to_owned(),
            "prod-eu".to_owned(),
            Duration::from_mins(15)
        )
    );
    assert_eq!(
        AccessTokenSettings::from_config(&client_auth_config(Vec::new()), "prod-eu"),
        Ok(settings())
    );
}

#[test]
fn issue_writes_the_rfc9068_header() {
    let issued = issue();
    assert_eq!(
        decode_part(issued.token.expose(), 0),
        json!({"alg": "EdDSA", "kid": "sk-1", "typ": "at+jwt"})
    );
}

#[test]
fn issue_writes_the_rfc9068_claims_and_the_client_labels() {
    let issued = issue();
    let mut written = decode_part(issued.token.expose(), 1);
    let jti = written.as_object_mut().unwrap().remove("jti").unwrap();
    assert_eq!(jti.as_str().unwrap().len(), 22);
    assert_eq!(
        written,
        json!({
            "iss": ISSUER, "sub": "billing-worker", "client_id": "billing-worker", "aud": AUDIENCE,
            "iat": NOW, "nbf": NOW, "exp": NOW + 900, "ostrel_labels": {"team": "payments"}
        })
    );
}

#[test]
fn a_token_issued_part_way_into_a_second_lives_at_least_the_lifetime_it_reports() {
    let now = at(NOW) + Duration::from_millis(400);

    let issued = issue_at(&tokens(), &billing_registry(), now);

    assert_eq!(issued.expires_in, Duration::from_mins(15));
    assert_eq!(issued.expires_at, at(NOW + 901));
    assert!(issued.expires_at.duration_since(now).unwrap() >= issued.expires_in);
}

#[test]
fn issue_reports_the_lifetime_of_the_token() {
    let issued = issue();
    assert_eq!(issued.expires_in, Duration::from_mins(15));
    assert_eq!(issued.expires_at, at(NOW + 900));
}

#[test]
fn issue_stamps_the_start_of_the_current_second_and_counts_the_lifetime_from_the_next_whole_one() {
    let issued = issue_at(
        &tokens(),
        &billing_registry(),
        at(NOW) + Duration::from_millis(999),
    );
    let written = decode_part(issued.token.expose(), 1);
    assert_eq!(written["iat"], json!(NOW));
    assert_eq!(written["exp"], json!(NOW + 901));
    assert_eq!(issued.expires_at, at(NOW + 901));
}

#[test]
fn issue_gives_every_token_its_own_jti() {
    let first = decode_part(issue().token.expose(), 1);
    let second = decode_part(issue().token.expose(), 1);
    assert_ne!(first["jti"], second["jti"]);
}

#[test]
fn issue_refuses_a_disabled_client() {
    let mut entry = client("billing-worker");
    entry.enabled = false;
    let registry = registry(vec![entry]);
    assert_eq!(
        tokens()
            .issue(registry.get("billing-worker").unwrap(), at(NOW))
            .unwrap_err(),
        IssueError::ClientDisabled {
            client_id: "billing-worker".to_owned()
        }
    );
}

#[test]
fn access_token_debug_output_is_redacted() {
    let issued = issue();
    assert_eq!(format!("{:?}", issued.token), "AccessToken(<redacted>)");
}

#[test]
fn validate_returns_the_client_with_its_current_registry_labels() {
    let issued = issue();
    let relabelled = registry(vec![labelled("billing-worker", "finance")]);
    assert_eq!(
        tokens().validate(issued.token.expose(), &relabelled, at(NOW + 60)),
        Ok(AuthenticatedClient {
            identity: ClientIdentity {
                id: "billing-worker".to_owned(),
                labels: BTreeMap::from([("team".to_owned(), "finance".to_owned())]),
            },
            expires_at: at(NOW + 900),
        })
    );
}

#[test]
fn validate_rejects_a_still_valid_token_of_a_client_disabled_since() {
    let issued = issue();
    let mut entry = client("billing-worker");
    entry.enabled = false;
    assert_eq!(
        tokens().validate(issued.token.expose(), &registry(vec![entry]), at(NOW + 60)),
        Err(AccessTokenError::Client(
            ClientLookupError::ClientDisabled {
                client_id: "billing-worker".to_owned()
            }
        ))
    );
}

#[test]
fn validate_rejects_a_still_valid_token_of_a_client_removed_since() {
    let issued = issue();
    assert_eq!(
        tokens().validate(issued.token.expose(), &registry(Vec::new()), at(NOW + 60)),
        Err(AccessTokenError::Client(ClientLookupError::UnknownClient {
            client_id: "billing-worker".to_owned()
        }))
    );
}

#[test]
fn validate_accepts_a_token_within_the_clock_skew_after_expiry_and_rejects_it_after() {
    let issued = issue();
    assert_eq!(
        tokens()
            .validate(issued.token.expose(), &billing_registry(), at(NOW + 929))
            .map(|client| client.expires_at),
        Ok(at(NOW + 900))
    );
    assert_eq!(
        tokens().validate(issued.token.expose(), &billing_registry(), at(NOW + 930)),
        Err(AccessTokenError::Claims(ClaimError::Expired))
    );
}

#[test]
fn validate_accepts_a_token_signed_by_a_key_demoted_to_verify_only() {
    let issued = issue();
    let rotated = AccessTokens::new(
        settings(),
        keys(&json!([
            {"kid": "sk-2", "status": "active", "jwk": TestKey::ed25519_private_jwk(2)},
            {"kid": "sk-1", "status": "verify_only", "jwk": TestKey::ed25519(1).public_jwk("x")},
        ])),
    );
    assert_eq!(
        rotated
            .validate(issued.token.expose(), &billing_registry(), at(NOW + 60))
            .map(|client| client.identity.id),
        Ok("billing-worker".to_owned())
    );
}

#[test]
fn validate_rejects_a_token_signed_by_a_key_removed_from_the_set() {
    let issued = issue();
    let rotated = AccessTokens::new(
        settings(),
        keys(&json!([{"kid": "sk-2", "status": "active", "jwk": TestKey::ed25519_private_jwk(2)}])),
    );
    assert_eq!(
        rotated.validate(issued.token.expose(), &billing_registry(), at(NOW + 60)),
        Err(AccessTokenError::Jws(JwsError::KeySelection(
            KeySelectionError::UnknownKey {
                kid: Some("sk-1".to_owned())
            }
        )))
    );
}

#[test]
fn validate_requires_the_at_jwt_token_type() {
    for found in [None, Some("JWT"), Some("application/jwt")] {
        let token = signed(found, &claims());
        assert_eq!(
            tokens().validate(&token, &billing_registry(), at(NOW)),
            Err(AccessTokenError::WrongTokenType {
                found: found.map(str::to_owned)
            }),
            "{found:?}"
        );
    }
}

#[test]
fn validate_accepts_the_media_type_form_of_the_token_type_in_any_letter_case() {
    for token_type in ["application/at+jwt", "AT+JWT", "Application/At+Jwt"] {
        let token = signed(Some(token_type), &claims());
        assert_eq!(
            tokens()
                .validate(&token, &billing_registry(), at(NOW))
                .map(|client| client.identity.id),
            Ok("billing-worker".to_owned()),
            "{token_type}"
        );
    }
}

#[test]
fn validate_rejects_another_issuer_or_audience() {
    let mut foreign = claims();
    foreign["iss"] = json!("https://other.example");
    assert_eq!(
        tokens().validate(
            &signed(Some("at+jwt"), &foreign),
            &billing_registry(),
            at(NOW)
        ),
        Err(AccessTokenError::Claims(ClaimError::IssuerMismatch {
            found: "https://other.example".to_owned()
        }))
    );
    let mut elsewhere = claims();
    elsewhere["aud"] = json!("ostrel-staging");
    assert_eq!(
        tokens().validate(
            &signed(Some("at+jwt"), &elsewhere),
            &billing_registry(),
            at(NOW)
        ),
        Err(AccessTokenError::Claims(ClaimError::AudienceMismatch))
    );
}

#[test]
fn validate_requires_a_client_id_claim_equal_to_the_subject() {
    let mut missing = claims();
    missing.as_object_mut().unwrap().remove("client_id");
    assert_eq!(
        tokens().validate(
            &signed(Some("at+jwt"), &missing),
            &billing_registry(),
            at(NOW)
        ),
        Err(AccessTokenError::MissingClientId)
    );
    let mut different = claims();
    different["sub"] = json!("someone-else");
    assert_eq!(
        tokens().validate(
            &signed(Some("at+jwt"), &different),
            &billing_registry(),
            at(NOW)
        ),
        Err(AccessTokenError::SubjectMismatch)
    );
}

#[test]
fn validate_rejects_an_unsigned_token() {
    let token = unsigned_token(
        &json!({"alg": "none", "kid": "sk-1", "typ": "at+jwt"}),
        &claims(),
    );
    assert_eq!(
        tokens().validate(&token, &billing_registry(), at(NOW)),
        Err(AccessTokenError::Jws(JwsError::Algorithm(
            AlgorithmError::None
        )))
    );
}

#[test]
fn validate_accepts_only_the_algorithms_ostrel_signs_with() {
    let token = TestKey::rsa().sign(
        &json!({"alg": "RS256", "kid": "sk-1", "typ": "at+jwt"}),
        &claims(),
    );
    assert_eq!(
        tokens().validate(&token, &billing_registry(), at(NOW)),
        Err(AccessTokenError::Jws(JwsError::AlgorithmNotAccepted {
            algorithm: JwsAlgorithm::Rs256
        }))
    );
}

#[test]
fn validate_rejects_garbage() {
    assert_eq!(
        tokens().validate("not-a-token", &billing_registry(), at(NOW)),
        Err(AccessTokenError::Jws(JwsError::Malformed(
            JwsMalformation::PartCount { found: 1 }
        )))
    );
}

#[test]
fn jwks_is_the_document_of_the_signing_keys() {
    assert_eq!(tokens().jwks(), first_keys().jwks());
}

#[test]
fn issue_refuses_a_clock_before_the_unix_epoch() {
    let registry = billing_registry();
    assert_eq!(
        tokens()
            .issue(
                registry.get("billing-worker").unwrap(),
                SystemTime::UNIX_EPOCH - Duration::from_secs(1)
            )
            .unwrap_err(),
        IssueError::ClockBeforeEpoch
    );
}

#[test]
fn issue_refuses_an_expiry_beyond_the_representable_time() {
    let endless = AccessTokens::new(
        AccessTokenSettings::new(
            ISSUER.to_owned(),
            AUDIENCE.to_owned(),
            Duration::from_secs(u64::MAX),
        )
        .unwrap(),
        first_keys(),
    );
    let registry = billing_registry();
    assert_eq!(
        endless
            .issue(registry.get("billing-worker").unwrap(), at(NOW))
            .unwrap_err(),
        IssueError::ExpiryOutOfRange
    );
}

fn issue_to_anyone(client_id: &str, now: SystemTime) -> IssuedAccessToken {
    tokens()
        .issue(&RegisteredClient::anyone(client_id), now)
        .unwrap()
}

#[test]
fn validate_unregistered_names_the_client_of_a_token_no_registry_knows() {
    let issued = issue_to_anyone("never-registered", at(NOW));
    assert_eq!(
        tokens().validate_unregistered(issued.token.expose(), at(NOW + 60)),
        Ok(AuthenticatedClient {
            identity: ClientIdentity {
                id: "never-registered".to_owned(),
                labels: BTreeMap::new(),
            },
            expires_at: at(NOW + 900),
        })
    );
}

#[test]
fn validate_unregistered_ignores_the_labels_a_token_carries() {
    let issued = issue();
    assert_eq!(
        tokens()
            .validate_unregistered(issued.token.expose(), at(NOW))
            .map(|client| client.identity.labels),
        Ok(BTreeMap::new())
    );
}

#[test]
fn validate_unregistered_rejects_an_expired_token() {
    let issued = issue_to_anyone("never-registered", at(NOW));
    assert_eq!(
        tokens().validate_unregistered(issued.token.expose(), at(NOW + 930)),
        Err(AccessTokenError::Claims(ClaimError::Expired))
    );
}

#[test]
fn validate_unregistered_rejects_a_token_signed_by_another_key() {
    let issued = issue_to_anyone("never-registered", at(NOW));
    let other = AccessTokens::new(
        settings(),
        keys(&json!([{"kid": "sk-2", "status": "active", "jwk": TestKey::ed25519_private_jwk(2)}])),
    );
    assert_eq!(
        other.validate_unregistered(issued.token.expose(), at(NOW)),
        Err(AccessTokenError::Jws(JwsError::KeySelection(
            KeySelectionError::UnknownKey {
                kid: Some("sk-1".to_owned())
            }
        )))
    );
}

#[test]
fn validate_unregistered_rejects_garbage() {
    assert_eq!(
        tokens().validate_unregistered("not-a-token", at(NOW)),
        Err(AccessTokenError::Jws(JwsError::Malformed(
            JwsMalformation::PartCount { found: 1 }
        )))
    );
}

fn cached_tokens(capacity: usize) -> AccessTokens {
    AccessTokens::new(settings(), first_keys()).with_verified_cache(capacity)
}

#[test]
fn a_token_verified_is_not_verified_again_while_it_lives() {
    let tokens = cached_tokens(8);
    let registry = billing_registry();
    let issued = issue_at(&tokens, &registry, at(NOW));
    let token = issued.token.expose();

    let first = tokens.validate(token, &registry, at(NOW + 1)).unwrap();
    let second = tokens.validate(token, &registry, at(NOW + 2)).unwrap();

    assert_eq!((first, tokens.signature_checks()), (second, 1));
}

#[test]
fn a_token_is_verified_again_from_the_instant_it_expires() {
    let tokens = cached_tokens(8);
    let registry = billing_registry();
    let issued = issue_at(&tokens, &registry, at(NOW));
    let token = issued.token.expose();
    tokens.validate(token, &registry, at(NOW + 1)).unwrap();

    let _within_the_skew = tokens.validate(token, &registry, issued.expires_at);

    assert_eq!(tokens.signature_checks(), 2);
}

#[test]
fn a_full_cache_verifies_again_the_token_used_least_recently() {
    let tokens = cached_tokens(2);
    let registry = billing_registry();
    let [a, b, c] = [(); 3].map(|()| issue_at(&tokens, &registry, at(NOW)));
    for token in [&a, &b, &c] {
        tokens
            .validate(token.token.expose(), &registry, at(NOW + 1))
            .unwrap();
    }
    let before = tokens.signature_checks();

    tokens
        .validate(c.token.expose(), &registry, at(NOW + 2))
        .unwrap();
    tokens
        .validate(a.token.expose(), &registry, at(NOW + 2))
        .unwrap();

    assert_eq!(tokens.signature_checks() - before, 1);
}

#[test]
fn tokens_that_fail_verification_take_no_place_and_push_no_token_out() {
    let tokens = cached_tokens(1);
    let registry = billing_registry();
    let good = issue_at(&tokens, &registry, at(NOW));
    tokens
        .validate(good.token.expose(), &registry, at(NOW + 1))
        .unwrap();
    let before = tokens.signature_checks();

    for forged in 0..20 {
        let _refused = tokens.validate(
            &format!("{}x{forged}", good.token.expose()),
            &registry,
            at(NOW + 1),
        );
    }
    tokens
        .validate(good.token.expose(), &registry, at(NOW + 2))
        .unwrap();

    assert_eq!(tokens.signature_checks() - before, 20);
}
