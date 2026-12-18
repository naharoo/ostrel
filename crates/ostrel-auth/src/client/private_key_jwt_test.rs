use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use super::*;
use crate::client::{
    ClientAuthMethod, ClientLookupError, JTI_CACHE_CAPACITY, JwksCacheError, JwksFetchError,
    JwksFetcherBuildError,
};
use crate::jwt::{AlgorithmError, ClaimError, JwsError, KeySelectionError, SignatureError};
use crate::test_support::{
    FakeFetcher, TestKey, at, client, hmac_token, private_key_client, private_key_uri_client,
    registry, secret_client, unsigned_token,
};

const NOW: u64 = 1_800_000_000;
const PARTNER: &str = "partner-gateway";
const TOKEN_ENDPOINT: &str = "https://ostrel.internal.acme.com/oauth2/token";
const ISSUER: &str = "https://ostrel.internal.acme.com";
const PARTNER_JWKS_URI: &str = "https://partner.example.com/jwks.json";

fn partner_key() -> TestKey {
    TestKey::ed25519(1)
}

fn policy() -> JwksRefreshPolicy {
    JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30)).unwrap()
}

fn clients() -> ClientRegistry {
    registry(vec![
        private_key_client(PARTNER, &partner_key()),
        secret_client("legacy-batch", "s3cr3t"),
        client("no-method"),
    ])
}

fn verifier_over(registry: &ClientRegistry) -> PrivateKeyJwt {
    PrivateKeyJwt::new(
        TOKEN_ENDPOINT.to_owned(),
        ISSUER.to_owned(),
        registry,
        |uri| panic!("no jwks_uri client expected, asked for {uri}"),
        policy(),
    )
    .unwrap()
}

fn claims() -> Value {
    json!({"iss": PARTNER, "sub": PARTNER, "aud": TOKEN_ENDPOINT, "exp": NOW + 60, "jti": "jti-1"})
}

fn with(member: &str, value: Value) -> Value {
    let mut claims = claims();
    claims[member] = value;
    claims
}

fn without(member: &str) -> Value {
    let mut claims = claims();
    claims.as_object_mut().unwrap().remove(member);
    claims
}

fn signed_by(key: &TestKey, claims: &Value) -> ClientAssertion {
    let algorithm = "EdDSA";
    ClientAssertion::new(key.sign(&json!({"alg": algorithm, "kid": "pk-1"}), claims))
}

fn assertion(claims: &Value) -> ClientAssertion {
    signed_by(&partner_key(), claims)
}

const ARRIVED_AT: &str = "https://ostrel.acme.com:8443/oauth2/token";

async fn authenticate_arrived(
    claims: &Value,
    arrived_at: Option<&str>,
) -> Result<String, PrivateKeyJwtError> {
    let registry = clients();
    let verifier = verifier_over(&registry);
    let checked = verifier
        .verify(&assertion(claims), None, &registry, arrived_at, at(NOW))
        .await?;
    verifier
        .admit(&checked, at(NOW))
        .map(|client| client.id().to_owned())
}

async fn authenticate_at(
    verifier: &PrivateKeyJwt,
    registry: &ClientRegistry,
    assertion: &ClientAssertion,
    requested: Option<&str>,
    seconds: u64,
) -> Result<String, PrivateKeyJwtError> {
    let checked = verifier
        .verify(assertion, requested, registry, None, at(seconds))
        .await?;
    verifier
        .admit(&checked, at(seconds))
        .map(|client| client.id().to_owned())
}

async fn authenticate(claims: &Value) -> Result<String, PrivateKeyJwtError> {
    let registry = clients();
    authenticate_at(
        &verifier_over(&registry),
        &registry,
        &assertion(claims),
        None,
        NOW,
    )
    .await
}

#[tokio::test]
async fn a_valid_assertion_authenticates_the_client_that_signed_it() {
    assert_eq!(authenticate(&claims()).await, Ok(PARTNER.to_owned()));
}

#[tokio::test]
async fn the_issuer_is_as_good_an_audience_as_the_token_endpoint() {
    assert_eq!(
        authenticate(&with("aud", json!(ISSUER))).await,
        Ok(PARTNER.to_owned())
    );
}

#[tokio::test]
async fn an_audience_list_holding_the_token_endpoint_is_accepted() {
    assert_eq!(
        authenticate(&with(
            "aud",
            json!(["https://elsewhere.example", TOKEN_ENDPOINT])
        ))
        .await,
        Ok(PARTNER.to_owned())
    );
}

#[tokio::test]
async fn a_foreign_audience_is_refused() {
    assert_eq!(
        authenticate(&with(
            "aud",
            json!("https://elsewhere.example/oauth2/token")
        ))
        .await,
        Err(PrivateKeyJwtError::Claims(ClaimError::AudienceMismatch))
    );
}

#[tokio::test]
async fn a_missing_audience_is_refused() {
    assert_eq!(
        authenticate(&without("aud")).await,
        Err(PrivateKeyJwtError::Claims(ClaimError::MissingClaim {
            claim: "aud"
        }))
    );
}

#[tokio::test]
async fn a_subject_other_than_the_issuer_is_refused() {
    assert_eq!(
        authenticate(&with("sub", json!("legacy-batch"))).await,
        Err(PrivateKeyJwtError::SubjectMismatch)
    );
}

#[tokio::test]
async fn a_missing_subject_is_refused() {
    assert_eq!(
        authenticate(&without("sub")).await,
        Err(PrivateKeyJwtError::SubjectMismatch)
    );
}

#[tokio::test]
async fn a_missing_issuer_is_refused() {
    assert_eq!(
        authenticate(&without("iss")).await,
        Err(PrivateKeyJwtError::MissingIssuer)
    );
}

#[tokio::test]
async fn an_expiry_exactly_five_minutes_ahead_is_accepted() {
    assert_eq!(
        authenticate(&with("exp", json!(NOW + 300))).await,
        Ok(PARTNER.to_owned())
    );
}

#[tokio::test]
async fn an_expiry_one_second_under_five_minutes_ahead_is_accepted() {
    assert_eq!(
        authenticate(&with("exp", json!(NOW + 299))).await,
        Ok(PARTNER.to_owned())
    );
}

#[tokio::test]
async fn an_expiry_one_second_over_five_minutes_ahead_is_refused() {
    assert_eq!(
        authenticate(&with("exp", json!(NOW + 301))).await,
        Err(PrivateKeyJwtError::LifetimeTooLong)
    );
}

#[tokio::test]
async fn an_assertion_expiring_now_is_expired() {
    assert_eq!(
        authenticate(&with("exp", json!(NOW))).await,
        Err(PrivateKeyJwtError::Claims(ClaimError::Expired))
    );
}

#[tokio::test]
async fn an_assertion_that_expired_a_second_ago_is_expired() {
    assert_eq!(
        authenticate(&with("exp", json!(NOW - 1))).await,
        Err(PrivateKeyJwtError::Claims(ClaimError::Expired))
    );
}

#[tokio::test]
async fn an_assertion_without_an_expiry_is_refused() {
    assert_eq!(
        authenticate(&without("exp")).await,
        Err(PrivateKeyJwtError::Claims(ClaimError::MissingClaim {
            claim: "exp"
        }))
    );
}

#[tokio::test]
async fn an_assertion_not_valid_yet_is_refused() {
    assert_eq!(
        authenticate(&with("nbf", json!(NOW + 1))).await,
        Err(PrivateKeyJwtError::Claims(ClaimError::NotYetValid))
    );
}

#[tokio::test]
async fn an_assertion_issued_ten_seconds_ahead_is_accepted() {
    assert_eq!(
        authenticate(&with("iat", json!(NOW + 10))).await,
        Ok(PARTNER.to_owned())
    );
}

#[tokio::test]
async fn an_assertion_issued_eleven_seconds_ahead_is_refused() {
    assert_eq!(
        authenticate(&with("iat", json!(NOW + 11))).await,
        Err(PrivateKeyJwtError::Claims(ClaimError::IssuedInFuture))
    );
}

#[tokio::test]
async fn an_assertion_issued_a_fraction_of_a_second_ahead_is_accepted() {
    assert_eq!(
        authenticate(&with("iat", json!(1_800_000_000.4_f64))).await,
        Ok(PARTNER.to_owned())
    );
}

#[tokio::test]
async fn the_leeway_of_the_issue_time_does_not_reach_the_not_before_time() {
    assert_eq!(
        authenticate(&with("nbf", json!(NOW + 1))).await,
        Err(PrivateKeyJwtError::Claims(ClaimError::NotYetValid))
    );
}

#[tokio::test]
async fn an_assertion_without_a_jti_is_refused() {
    assert_eq!(
        authenticate(&without("jti")).await,
        Err(PrivateKeyJwtError::MissingJti)
    );
}

#[tokio::test]
async fn an_empty_jti_is_refused() {
    assert_eq!(
        authenticate(&with("jti", json!(""))).await,
        Err(PrivateKeyJwtError::MissingJti)
    );
}

#[tokio::test]
async fn a_jti_that_is_not_a_string_is_refused() {
    assert_eq!(
        authenticate(&with("jti", json!(7))).await,
        Err(PrivateKeyJwtError::MissingJti)
    );
}

#[tokio::test]
async fn an_hmac_signed_assertion_is_refused() {
    let registry = clients();
    let forged = ClientAssertion::new(hmac_token(
        &json!({"alg": "HS256", "kid": "pk-1"}),
        &claims(),
        b"the-public-key-as-a-secret",
    ));
    assert_eq!(
        authenticate_at(&verifier_over(&registry), &registry, &forged, None, NOW).await,
        Err(PrivateKeyJwtError::Jws(JwsError::Algorithm(
            AlgorithmError::Hmac {
                name: "HS256".to_owned()
            }
        )))
    );
}

#[tokio::test]
async fn an_unsigned_assertion_is_refused() {
    let registry = clients();
    let forged = ClientAssertion::new(unsigned_token(
        &json!({"alg": "none", "kid": "pk-1"}),
        &claims(),
    ));
    assert_eq!(
        authenticate_at(&verifier_over(&registry), &registry, &forged, None, NOW).await,
        Err(PrivateKeyJwtError::Jws(JwsError::Algorithm(
            AlgorithmError::None
        )))
    );
}

#[tokio::test]
async fn an_assertion_with_an_unknown_kid_is_refused() {
    let registry = clients();
    let stranger = ClientAssertion::new(
        partner_key().sign(&json!({"alg": "EdDSA", "kid": "pk-9"}), &claims()),
    );
    assert_eq!(
        authenticate_at(&verifier_over(&registry), &registry, &stranger, None, NOW).await,
        Err(PrivateKeyJwtError::Jws(JwsError::KeySelection(
            KeySelectionError::UnknownKey {
                kid: Some("pk-9".to_owned())
            }
        )))
    );
}

#[tokio::test]
async fn an_assertion_signed_by_another_key_is_refused() {
    let registry = clients();
    assert_eq!(
        authenticate_at(
            &verifier_over(&registry),
            &registry,
            &signed_by(&TestKey::ed25519(2), &claims()),
            None,
            NOW
        )
        .await,
        Err(PrivateKeyJwtError::Jws(JwsError::Signature(
            SignatureError::Invalid
        )))
    );
}

#[tokio::test]
async fn a_client_that_authenticates_with_a_secret_may_not_present_an_assertion() {
    let registry = clients();
    let claims = json!({"iss": "legacy-batch", "sub": "legacy-batch", "aud": TOKEN_ENDPOINT, "exp": NOW + 60, "jti": "j"});
    assert_eq!(
        authenticate_at(
            &verifier_over(&registry),
            &registry,
            &assertion(&claims),
            None,
            NOW
        )
        .await,
        Err(PrivateKeyJwtError::Client(
            ClientLookupError::MethodNotAllowed {
                client_id: "legacy-batch".to_owned(),
                method: ClientAuthMethod::PrivateKeyJwt,
            }
        ))
    );
}

#[tokio::test]
async fn an_assertion_of_an_unknown_client_is_refused() {
    let claims = json!({"iss": "stranger", "sub": "stranger", "aud": TOKEN_ENDPOINT, "exp": NOW + 60, "jti": "j"});
    assert_eq!(
        authenticate(&claims).await,
        Err(PrivateKeyJwtError::Client(
            ClientLookupError::UnknownClient {
                client_id: "stranger".to_owned()
            }
        ))
    );
}

#[tokio::test]
async fn an_assertion_of_a_disabled_client_is_refused() {
    let mut retired = private_key_client("retired", &partner_key());
    retired.enabled = false;
    let registry = registry(vec![retired]);
    let claims = json!({"iss": "retired", "sub": "retired", "aud": TOKEN_ENDPOINT, "exp": NOW + 60, "jti": "j"});
    assert_eq!(
        authenticate_at(
            &verifier_over(&registry),
            &registry,
            &assertion(&claims),
            None,
            NOW
        )
        .await,
        Err(PrivateKeyJwtError::Client(
            ClientLookupError::ClientDisabled {
                client_id: "retired".to_owned()
            }
        ))
    );
}

#[tokio::test]
async fn a_client_id_parameter_other_than_the_issuer_is_refused() {
    let registry = clients();
    assert_eq!(
        authenticate_at(
            &verifier_over(&registry),
            &registry,
            &assertion(&claims()),
            Some("legacy-batch"),
            NOW
        )
        .await,
        Err(PrivateKeyJwtError::RequestedClientMismatch {
            requested: "legacy-batch".to_owned(),
            found: PARTNER.to_owned()
        })
    );
}

#[tokio::test]
async fn a_client_id_parameter_equal_to_the_issuer_is_accepted() {
    let registry = clients();
    assert_eq!(
        authenticate_at(
            &verifier_over(&registry),
            &registry,
            &assertion(&claims()),
            Some(PARTNER),
            NOW
        )
        .await,
        Ok(PARTNER.to_owned())
    );
}

#[tokio::test]
async fn a_malformed_assertion_is_refused_as_malformed() {
    let registry = clients();
    let error = authenticate_at(
        &verifier_over(&registry),
        &registry,
        &ClientAssertion::new("not-a-jwt".to_owned()),
        None,
        NOW,
    )
    .await
    .unwrap_err();
    assert!(matches!(
        error,
        PrivateKeyJwtError::Jws(JwsError::Malformed(_))
    ));
}

fn uri_registry() -> ClientRegistry {
    registry(vec![private_key_uri_client(PARTNER, PARTNER_JWKS_URI)])
}

fn uri_verifier(registry: &ClientRegistry, fetcher: &FakeFetcher) -> PrivateKeyJwt {
    let fetch = fetcher.fetch_key_set();
    PrivateKeyJwt::new(
        TOKEN_ENDPOINT.to_owned(),
        ISSUER.to_owned(),
        registry,
        move |uri| {
            assert_eq!(uri, PARTNER_JWKS_URI);
            Ok(Arc::clone(&fetch))
        },
        policy(),
    )
    .unwrap()
}

#[test]
fn a_fetcher_that_cannot_be_built_for_a_jwks_uri_stops_the_verifier_from_being_built() {
    let registry = uri_registry();

    let built = PrivateKeyJwt::new(
        TOKEN_ENDPOINT.to_owned(),
        ISSUER.to_owned(),
        &registry,
        |_uri| Err(JwksFetcherBuildError::InvalidCaCertificate),
        policy(),
    );

    assert!(matches!(
        built,
        Err(JwksFetcherBuildError::InvalidCaCertificate)
    ));
}

#[tokio::test]
async fn a_client_with_a_jwks_uri_is_verified_with_the_keys_fetched_from_it() {
    let registry = uri_registry();
    let fetcher = FakeFetcher::answering(vec![Ok(partner_key().key_set("pk-1"))]);
    let verifier = uri_verifier(&registry, &fetcher);
    assert_eq!(
        authenticate_at(&verifier, &registry, &assertion(&claims()), None, NOW).await,
        Ok(PARTNER.to_owned())
    );
    assert_eq!(fetcher.fetches(), 1);
}

#[tokio::test]
async fn a_client_whose_jwks_uri_cannot_be_fetched_is_refused() {
    let registry = uri_registry();
    let fetcher = FakeFetcher::answering(vec![Err(JwksFetchError::Status {
        url: PARTNER_JWKS_URI.to_owned(),
        status: 503,
    })]);
    let verifier = uri_verifier(&registry, &fetcher);
    assert_eq!(
        authenticate_at(&verifier, &registry, &assertion(&claims()), None, NOW).await,
        Err(PrivateKeyJwtError::Keys(JwksCacheError::Fetch(
            JwksFetchError::Status {
                url: PARTNER_JWKS_URI.to_owned(),
                status: 503
            }
        )))
    );
}

#[tokio::test]
async fn a_jwks_uri_is_fetched_for_the_client_registered_with_it_only() {
    let registry = registry(vec![
        private_key_uri_client(PARTNER, PARTNER_JWKS_URI),
        private_key_client("inline-partner", &partner_key()),
    ]);
    let fetcher = FakeFetcher::answering(vec![Ok(partner_key().key_set("pk-1"))]);
    let verifier = uri_verifier(&registry, &fetcher);
    let claims = json!({"iss": "inline-partner", "sub": "inline-partner", "aud": TOKEN_ENDPOINT, "exp": NOW + 60, "jti": "j"});
    assert_eq!(
        authenticate_at(&verifier, &registry, &assertion(&claims), None, NOW).await,
        Ok("inline-partner".to_owned())
    );
    assert_eq!(fetcher.fetches(), 0);
}

#[test]
fn the_error_of_a_full_replay_cache_is_the_only_one_that_is_not_the_assertions_fault() {
    assert!(PrivateKeyJwtError::ReplayCacheFull.is_overload());
    assert!(!PrivateKeyJwtError::Replayed.is_overload());
    assert!(!PrivateKeyJwtError::MissingJti.is_overload());
}

#[tokio::test]
async fn a_replayed_assertion_is_refused_until_it_expires() {
    let registry = clients();
    let verifier = verifier_over(&registry);
    let first = assertion(&claims());
    assert_eq!(
        authenticate_at(&verifier, &registry, &first, None, NOW).await,
        Ok(PARTNER.to_owned())
    );
    assert_eq!(
        authenticate_at(&verifier, &registry, &first, None, NOW + 59).await,
        Err(PrivateKeyJwtError::Replayed)
    );
    assert_eq!(
        authenticate_at(&verifier, &registry, &first, None, NOW + 60).await,
        Err(PrivateKeyJwtError::Claims(ClaimError::Expired))
    );
}

#[tokio::test]
async fn the_jti_of_an_expired_assertion_may_be_used_again_by_a_new_one() {
    let registry = clients();
    let verifier = verifier_over(&registry);
    authenticate_at(&verifier, &registry, &assertion(&claims()), None, NOW)
        .await
        .unwrap();
    let again = assertion(&with("exp", json!(NOW + 160)));
    assert_eq!(
        authenticate_at(&verifier, &registry, &again, None, NOW + 60).await,
        Ok(PARTNER.to_owned())
    );
}

#[tokio::test]
async fn a_refused_assertion_does_not_use_up_its_jti() {
    let registry = clients();
    let verifier = verifier_over(&registry);
    let forged = signed_by(&TestKey::ed25519(2), &claims());
    assert_eq!(
        authenticate_at(&verifier, &registry, &forged, None, NOW)
            .await
            .unwrap_err(),
        PrivateKeyJwtError::Jws(JwsError::Signature(SignatureError::Invalid))
    );
    assert_eq!(
        authenticate_at(&verifier, &registry, &assertion(&claims()), None, NOW).await,
        Ok(PARTNER.to_owned())
    );
}

#[tokio::test]
async fn a_client_id_mismatch_does_not_use_up_the_jti() {
    let registry = clients();
    let verifier = verifier_over(&registry);
    let signed = assertion(&claims());
    assert!(
        authenticate_at(&verifier, &registry, &signed, Some("other"), NOW)
            .await
            .is_err()
    );
    assert_eq!(
        authenticate_at(&verifier, &registry, &signed, None, NOW).await,
        Ok(PARTNER.to_owned())
    );
}

#[tokio::test]
async fn the_same_jti_of_two_clients_is_two_assertions() {
    let registry = registry(vec![
        private_key_client(PARTNER, &partner_key()),
        private_key_client("other-partner", &partner_key()),
    ]);
    let verifier = verifier_over(&registry);
    let other = json!({"iss": "other-partner", "sub": "other-partner", "aud": TOKEN_ENDPOINT, "exp": NOW + 60, "jti": "jti-1"});
    assert_eq!(
        authenticate_at(&verifier, &registry, &assertion(&claims()), None, NOW).await,
        Ok(PARTNER.to_owned())
    );
    assert_eq!(
        authenticate_at(&verifier, &registry, &assertion(&other), None, NOW).await,
        Ok("other-partner".to_owned())
    );
}

#[tokio::test]
async fn once_the_cache_holds_one_hundred_thousand_live_jtis_a_new_assertion_is_refused() {
    let registry = clients();
    let verifier = verifier_over(&registry);
    for index in 0..JTI_CACHE_CAPACITY {
        verifier
            .jtis
            .admit(PARTNER, &format!("old-{index}"), at(NOW + 60), at(NOW))
            .unwrap();
    }
    assert_eq!(
        authenticate_at(&verifier, &registry, &assertion(&claims()), None, NOW).await,
        Err(PrivateKeyJwtError::ReplayCacheFull)
    );
    assert_eq!(
        authenticate_at(
            &verifier,
            &registry,
            &assertion(&with("jti", json!("old-7"))),
            None,
            NOW
        )
        .await,
        Err(PrivateKeyJwtError::Replayed)
    );
    assert_eq!(
        authenticate_at(
            &verifier,
            &registry,
            &assertion(&with("exp", json!(NOW + 160))),
            None,
            NOW + 60
        )
        .await,
        Ok(PARTNER.to_owned())
    );
}

#[tokio::test]
async fn the_url_the_request_arrived_at_is_as_good_an_audience_as_the_token_endpoint() {
    assert_eq!(
        authenticate_arrived(&with("aud", json!(ARRIVED_AT)), Some(ARRIVED_AT)).await,
        Ok(PARTNER.to_owned())
    );
}

#[tokio::test]
async fn an_audience_list_holding_the_url_the_request_arrived_at_is_accepted() {
    assert_eq!(
        authenticate_arrived(
            &with("aud", json!(["https://other.example", ARRIVED_AT])),
            Some(ARRIVED_AT)
        )
        .await,
        Ok(PARTNER.to_owned())
    );
}

#[tokio::test]
async fn the_configured_endpoint_and_issuer_are_still_accepted_where_the_arrival_url_is_known() {
    assert_eq!(
        authenticate_arrived(&claims(), Some(ARRIVED_AT)).await,
        Ok(PARTNER.to_owned())
    );
    assert_eq!(
        authenticate_arrived(&with("aud", json!(ISSUER)), Some(ARRIVED_AT)).await,
        Ok(PARTNER.to_owned())
    );
}

#[tokio::test]
async fn an_audience_naming_a_url_the_request_did_not_arrive_at_is_refused() {
    assert_eq!(
        authenticate_arrived(
            &with("aud", json!("https://ostrel.acme.com:8444/oauth2/token")),
            Some(ARRIVED_AT)
        )
        .await,
        Err(PrivateKeyJwtError::Claims(ClaimError::AudienceMismatch))
    );
}

#[tokio::test]
async fn the_arrival_url_is_no_audience_where_the_listener_does_not_know_it() {
    assert_eq!(
        authenticate_arrived(&with("aud", json!(ARRIVED_AT)), None).await,
        Err(PrivateKeyJwtError::Claims(ClaimError::AudienceMismatch))
    );
}

#[tokio::test]
async fn a_prefix_of_the_arrival_url_is_not_an_audience() {
    assert_eq!(
        authenticate_arrived(
            &with("aud", json!("https://ostrel.acme.com:8443")),
            Some(ARRIVED_AT)
        )
        .await,
        Err(PrivateKeyJwtError::Claims(ClaimError::AudienceMismatch))
    );
}
