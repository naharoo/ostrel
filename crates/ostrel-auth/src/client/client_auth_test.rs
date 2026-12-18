use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::cel::{CelCompiler, CelLimits};
use crate::client::{
    AccessTokenSettings, AccessTokens, BasicCredentials, ClientAssertion, ClientAuthMethod,
    ClientLookupError, ClientRegistry, ClientSecret, Federation, FederationError, IssueError,
    JwksRefreshPolicy, OAuthError, PrivateKeyJwt, PrivateKeyJwtError, RateLimit, RateLimited,
    SigningKeySet, TokenEndpointLimits, TokenRequest, TokenRequestError,
};
use crate::jwt::{JwsError, KeySelectionError};
use crate::test_support::{
    FakeFetcher, K8S_ISSUER, TestKey, at, federated_client, k8s_federation_entry,
    private_key_client, registry, secret_client,
};

const NOW: u64 = 1_800_000_000;
const WORKER: &str = "system:serviceaccount:payments:billing-worker";

fn signing_keys() -> SigningKeySet {
    SigningKeySet::from_json(
        json!({"keys": [
            {"kid": "sk-2", "status": "active", "jwk": TestKey::ed25519_private_jwk(2)},
            {"kid": "sk-1", "status": "verify_only", "jwk": TestKey::ed25519(1).public_jwk("x")},
        ]})
        .to_string()
        .as_bytes(),
    )
    .unwrap()
}

fn client_auth_with(registry: ClientRegistry) -> ClientAuth {
    let settings = AccessTokenSettings::new(
        "https://ostrel.internal.acme.com".to_owned(),
        "ostrel-prod".to_owned(),
        Duration::from_mins(15),
    )
    .unwrap();
    let federation = Federation::new(
        vec![(
            k8s_federation_entry(),
            FakeFetcher::answering(vec![Ok(TestKey::rsa().key_set("k8s-1"))]).fetch_key_set(),
        )],
        &CelCompiler::new(CelLimits::try_from(&ostrel_config::CelLimitsConfig::default()).unwrap()),
        JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30)).unwrap(),
    )
    .unwrap();
    ClientAuth::new(
        registry,
        AccessTokens::new(settings, signing_keys()),
        federation,
    )
}

fn clients() -> ClientRegistry {
    registry(vec![
        secret_client("legacy-batch", "s3cr3t"),
        federated_client(WORKER, "k8s"),
    ])
}

fn secret_request(client_id: &str, secret: &str) -> TokenRequest {
    TokenRequest {
        grant_type: Some("client_credentials".to_owned()),
        basic_credentials: Some(BasicCredentials {
            client_id: client_id.to_owned(),
            client_secret: ClientSecret::new(secret.to_owned()),
        }),
        ..TokenRequest::default()
    }
}

fn assertion_request(sub: &str) -> TokenRequest {
    let claims = json!({"iss": K8S_ISSUER, "sub": sub, "aud": "ostrel", "exp": NOW + 3600});
    TokenRequest {
        grant_type: Some("client_credentials".to_owned()),
        client_assertion_type: Some(
            "urn:ietf:params:oauth:client-assertion-type:jwt-bearer".to_owned(),
        ),
        client_assertion: Some(ClientAssertion::new(
            TestKey::rsa().sign(&json!({"alg": "RS256", "kid": "k8s-1"}), &claims),
        )),
        ..TokenRequest::default()
    }
}

#[tokio::test]
async fn a_client_secret_buys_a_token_that_validates_as_that_client() {
    let auth = client_auth_with(clients());
    let issued = auth
        .issue_token(
            &secret_request("legacy-batch", "s3cr3t"),
            &TokenEndpointLimits::default(),
            at(NOW),
        )
        .await
        .unwrap();
    let client = auth
        .validate_access_token(issued.token.expose(), at(NOW + 60))
        .unwrap();
    assert_eq!(client.identity.id, "legacy-batch");
    assert_eq!(client.expires_at, at(NOW + 900));
}

#[tokio::test]
async fn a_federated_assertion_buys_a_token_for_the_mapped_client() {
    let auth = client_auth_with(clients());
    let issued = auth
        .issue_token(
            &assertion_request(WORKER),
            &TokenEndpointLimits::default(),
            at(NOW),
        )
        .await
        .unwrap();
    let client = auth
        .validate_access_token(issued.token.expose(), at(NOW))
        .unwrap();
    assert_eq!(client.identity.id, WORKER);
}

#[tokio::test]
async fn a_wrong_secret_is_an_invalid_client() {
    let error = client_auth_with(clients())
        .issue_token(
            &secret_request("legacy-batch", "guess"),
            &TokenEndpointLimits::default(),
            at(NOW),
        )
        .await
        .unwrap_err();
    assert_eq!(
        error,
        TokenEndpointError::Client(ClientLookupError::SecretMismatch {
            client_id: "legacy-batch".to_owned()
        })
    );
    assert_eq!(error.oauth_error(), OAuthError::InvalidClient);
}

#[tokio::test]
async fn a_refused_assertion_is_an_invalid_client() {
    let error = client_auth_with(clients())
        .issue_token(
            &assertion_request("alice"),
            &TokenEndpointLimits::default(),
            at(NOW),
        )
        .await
        .unwrap_err();
    assert_eq!(
        error,
        TokenEndpointError::Federation(FederationError::ConditionNotMet {
            entry: "k8s".to_owned()
        })
    );
    assert_eq!(error.oauth_error(), OAuthError::InvalidClient);
}

#[tokio::test]
async fn a_malformed_request_keeps_its_own_oauth_error() {
    let request = TokenRequest {
        grant_type: Some("password".to_owned()),
        ..secret_request("legacy-batch", "s3cr3t")
    };
    let error = client_auth_with(clients())
        .issue_token(&request, &TokenEndpointLimits::default(), at(NOW))
        .await
        .unwrap_err();
    assert_eq!(
        error,
        TokenEndpointError::Request(TokenRequestError::UnsupportedGrantType {
            grant_type: "password".to_owned()
        })
    );
    assert_eq!(error.oauth_error(), OAuthError::UnsupportedGrantType);
}

#[test]
fn issue_errors_map_to_oauth_errors() {
    assert_eq!(
        TokenEndpointError::Issue(IssueError::ClientDisabled {
            client_id: "a".to_owned()
        })
        .oauth_error(),
        OAuthError::InvalidClient
    );
    assert_eq!(
        TokenEndpointError::Issue(IssueError::Signing).oauth_error(),
        OAuthError::ServerError
    );
    assert_eq!(OAuthError::ServerError.code(), "server_error");
}

#[tokio::test]
async fn a_token_of_a_client_disabled_by_the_next_restart_is_rejected() {
    let before = client_auth_with(clients());
    let issued = before
        .issue_token(
            &secret_request("legacy-batch", "s3cr3t"),
            &TokenEndpointLimits::default(),
            at(NOW),
        )
        .await
        .unwrap();
    let mut disabled = secret_client("legacy-batch", "s3cr3t");
    disabled.enabled = false;
    let after = client_auth_with(registry(vec![disabled]));
    assert_eq!(
        after.validate_access_token(issued.token.expose(), at(NOW + 60)),
        Err(AccessTokenError::Client(
            ClientLookupError::ClientDisabled {
                client_id: "legacy-batch".to_owned()
            }
        ))
    );
}

#[test]
fn jwks_publishes_the_active_and_verify_only_keys() {
    let jwks = client_auth_with(clients()).jwks();
    let kids: Vec<&str> = jwks["keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|key| key["kid"].as_str().unwrap())
        .collect();
    assert_eq!(kids, ["sk-2", "sk-1"]);
}

fn one_per_second() -> TokenEndpointLimits {
    TokenEndpointLimits::new(RateLimit::new(NonZeroU32::MIN, NonZeroU32::MIN).unwrap())
}

const ONE_SECOND: RateLimited = RateLimited {
    retry_after: Duration::from_secs(1),
};

fn assertion_request_claiming(sub: &str, client_id: &str) -> TokenRequest {
    TokenRequest {
        client_id: Some(client_id.to_owned()),
        ..assertion_request(sub)
    }
}

#[tokio::test]
async fn bad_secrets_claiming_a_client_do_not_spend_its_bucket() {
    let auth = client_auth_with(clients());
    let limits = TokenEndpointLimits::default();
    for _ in 0..40 {
        assert_eq!(
            auth.issue_token(&secret_request("legacy-batch", "guess"), &limits, at(NOW))
                .await
                .unwrap_err(),
            TokenEndpointError::Client(ClientLookupError::SecretMismatch {
                client_id: "legacy-batch".to_owned()
            })
        );
    }
    assert!(
        auth.issue_token(&secret_request("legacy-batch", "s3cr3t"), &limits, at(NOW))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn a_client_that_authenticates_is_limited_by_its_own_bucket() {
    let auth = client_auth_with(clients());
    let limits = one_per_second();
    auth.issue_token(&secret_request("legacy-batch", "s3cr3t"), &limits, at(NOW))
        .await
        .unwrap();
    assert_eq!(
        auth.issue_token(&secret_request("legacy-batch", "s3cr3t"), &limits, at(NOW))
            .await
            .unwrap_err(),
        TokenEndpointError::RateLimited(ONE_SECOND)
    );
}

#[tokio::test]
async fn a_bad_secret_is_refused_as_such_while_the_clients_bucket_is_spent() {
    let auth = client_auth_with(clients());
    let limits = one_per_second();
    auth.issue_token(&secret_request("legacy-batch", "s3cr3t"), &limits, at(NOW))
        .await
        .unwrap();
    assert_eq!(
        auth.issue_token(&secret_request("legacy-batch", "guess"), &limits, at(NOW))
            .await
            .unwrap_err(),
        TokenEndpointError::Client(ClientLookupError::SecretMismatch {
            client_id: "legacy-batch".to_owned()
        })
    );
}

#[tokio::test]
async fn another_client_is_not_limited_by_a_busy_one() {
    let auth = client_auth_with(registry(vec![
        secret_client("legacy-batch", "s3cr3t"),
        secret_client("other-batch", "0th3r"),
    ]));
    let limits = one_per_second();
    auth.issue_token(&secret_request("legacy-batch", "s3cr3t"), &limits, at(NOW))
        .await
        .unwrap();
    let issued = auth
        .issue_token(&secret_request("other-batch", "0th3r"), &limits, at(NOW))
        .await
        .unwrap();
    assert_eq!(
        auth.validate_access_token(issued.token.expose(), at(NOW))
            .unwrap()
            .identity
            .id,
        "other-batch"
    );
}

#[tokio::test]
async fn an_assertion_with_a_client_id_is_limited_by_it_once_verified() {
    let auth = client_auth_with(clients());
    let limits = one_per_second();
    auth.issue_token(
        &assertion_request_claiming(WORKER, WORKER),
        &limits,
        at(NOW),
    )
    .await
    .unwrap();
    assert_eq!(
        auth.issue_token(
            &assertion_request_claiming(WORKER, WORKER),
            &limits,
            at(NOW)
        )
        .await
        .unwrap_err(),
        TokenEndpointError::RateLimited(ONE_SECOND)
    );
}

#[tokio::test]
async fn an_assertion_that_fails_verification_does_not_spend_the_bucket_of_the_client_it_claims() {
    let auth = client_auth_with(clients());
    let limits = one_per_second();
    assert_eq!(
        auth.issue_token(
            &assertion_request_claiming("alice", WORKER),
            &limits,
            at(NOW)
        )
        .await
        .unwrap_err(),
        TokenEndpointError::Federation(FederationError::ConditionNotMet {
            entry: "k8s".to_owned()
        })
    );
    assert_eq!(limits.admit_client(WORKER, at(NOW)), Ok(()));
}

#[tokio::test]
async fn an_assertion_without_a_client_id_is_limited_by_the_client_it_maps_to() {
    let auth = client_auth_with(clients());
    let limits = one_per_second();
    auth.issue_token(&assertion_request(WORKER), &limits, at(NOW))
        .await
        .unwrap();
    assert_eq!(limits.admit_client(WORKER, at(NOW)), Err(ONE_SECOND));
    assert_eq!(
        auth.issue_token(&assertion_request(WORKER), &limits, at(NOW))
            .await
            .unwrap_err(),
        TokenEndpointError::RateLimited(ONE_SECOND)
    );
}

#[tokio::test]
async fn a_refused_assertion_without_a_client_id_charges_no_client() {
    let auth = client_auth_with(clients());
    let limits = one_per_second();
    assert_eq!(
        auth.issue_token(&assertion_request("alice"), &limits, at(NOW))
            .await
            .unwrap_err(),
        TokenEndpointError::Federation(FederationError::ConditionNotMet {
            entry: "k8s".to_owned()
        })
    );
    assert_eq!(limits.admit_client("alice", at(NOW)), Ok(()));
}

#[tokio::test]
async fn a_malformed_request_charges_no_client() {
    let auth = client_auth_with(clients());
    let limits = one_per_second();
    let malformed = TokenRequest {
        grant_type: Some("password".to_owned()),
        ..secret_request("legacy-batch", "s3cr3t")
    };
    assert_eq!(
        auth.issue_token(&malformed, &limits, at(NOW))
            .await
            .unwrap_err(),
        TokenEndpointError::Request(TokenRequestError::UnsupportedGrantType {
            grant_type: "password".to_owned()
        })
    );
    auth.issue_token(&secret_request("legacy-batch", "s3cr3t"), &limits, at(NOW))
        .await
        .unwrap();
}

#[test]
fn a_rate_limited_request_is_temporarily_unavailable_with_its_retry_after() {
    let error = TokenEndpointError::from(ONE_SECOND);
    assert_eq!(error.oauth_error(), OAuthError::TemporarilyUnavailable);
    assert_eq!(error.retry_after(), Some(Duration::from_secs(1)));
}

#[test]
fn other_refusals_have_no_retry_after() {
    assert_eq!(
        TokenEndpointError::Issue(IssueError::Signing).retry_after(),
        None
    );
    assert_eq!(
        TokenEndpointError::Request(TokenRequestError::MissingGrantType).retry_after(),
        None
    );
}

const SECONDS_IN_A_YEAR: u64 = 365 * 24 * 60 * 60;

fn open_auth() -> ClientAuth {
    ClientAuth::open_to_anyone(AccessTokens::new(
        AccessTokenSettings::new(
            "https://ostrel.internal.acme.com".to_owned(),
            "ostrel-prod".to_owned(),
            Duration::from_mins(15),
        )
        .unwrap(),
        signing_keys(),
    ))
}

fn id_only_request(client_id: Option<&str>) -> TokenRequest {
    TokenRequest {
        grant_type: Some("client_credentials".to_owned()),
        client_id: client_id.map(str::to_owned),
        ..TokenRequest::default()
    }
}

#[tokio::test]
async fn an_open_auth_issues_a_token_to_any_client_id_without_credentials() {
    let auth = open_auth();
    let issued = auth
        .issue_token(
            &id_only_request(Some("never-registered")),
            &TokenEndpointLimits::default(),
            at(NOW),
        )
        .await
        .unwrap();
    assert_eq!(
        auth.validate_access_token(issued.token.expose(), at(NOW + 60)),
        Ok(AuthenticatedClient {
            identity: crate::cel::ClientIdentity {
                id: "never-registered".to_owned(),
                labels: std::collections::BTreeMap::new(),
            },
            expires_at: at(NOW + 900),
        })
    );
}

#[tokio::test]
async fn an_open_auth_ignores_the_secret_a_request_carries() {
    let auth = open_auth();
    let issued = auth
        .issue_token(
            &secret_request("legacy-batch", "a secret nobody registered"),
            &TokenEndpointLimits::default(),
            at(NOW),
        )
        .await
        .unwrap();
    assert_eq!(
        auth.validate_access_token(issued.token.expose(), at(NOW))
            .unwrap()
            .identity
            .id,
        "legacy-batch"
    );
}

#[tokio::test]
async fn an_open_auth_refuses_a_request_that_names_no_client() {
    for request in [id_only_request(None), id_only_request(Some(""))] {
        let error = open_auth()
            .issue_token(&request, &TokenEndpointLimits::default(), at(NOW))
            .await
            .unwrap_err();
        assert_eq!(
            error,
            TokenEndpointError::Request(TokenRequestError::MissingClientId)
        );
        assert_eq!(error.oauth_error(), OAuthError::InvalidRequest);
    }
}

#[tokio::test]
async fn an_open_auth_keeps_the_grant_and_scope_rules_of_the_token_endpoint() {
    let wrong_grant = TokenRequest {
        grant_type: Some("password".to_owned()),
        ..id_only_request(Some("any"))
    };
    let with_scope = TokenRequest {
        scope: Some("admin".to_owned()),
        ..id_only_request(Some("any"))
    };
    assert_eq!(
        open_auth()
            .issue_token(&wrong_grant, &TokenEndpointLimits::default(), at(NOW))
            .await
            .unwrap_err(),
        TokenEndpointError::Request(TokenRequestError::UnsupportedGrantType {
            grant_type: "password".to_owned()
        })
    );
    assert_eq!(
        open_auth()
            .issue_token(&with_scope, &TokenEndpointLimits::default(), at(NOW))
            .await
            .unwrap_err(),
        TokenEndpointError::Request(TokenRequestError::ScopeNotSupported)
    );
}

#[tokio::test]
async fn an_open_auth_still_limits_the_rate_of_one_client_id() {
    let auth = open_auth();
    let limits = one_per_second();
    auth.issue_token(&id_only_request(Some("busy")), &limits, at(NOW))
        .await
        .unwrap();
    assert_eq!(
        auth.issue_token(&id_only_request(Some("busy")), &limits, at(NOW))
            .await
            .unwrap_err(),
        TokenEndpointError::RateLimited(ONE_SECOND)
    );
}

#[tokio::test]
async fn an_open_auth_still_refuses_a_token_it_did_not_sign() {
    let foreign = ClientAuth::open_to_anyone(AccessTokens::new(
        AccessTokenSettings::new(
            "https://ostrel.internal.acme.com".to_owned(),
            "ostrel-prod".to_owned(),
            Duration::from_mins(15),
        )
        .unwrap(),
        SigningKeySet::from_json(
            json!({"keys": [{"kid": "sk-9", "status": "active", "jwk": TestKey::ed25519_private_jwk(9)}]})
                .to_string()
                .as_bytes(),
        )
        .unwrap(),
    ));
    let issued = foreign
        .issue_token(
            &id_only_request(Some("intruder")),
            &TokenEndpointLimits::default(),
            at(NOW),
        )
        .await
        .unwrap();
    assert_eq!(
        open_auth().validate_access_token(issued.token.expose(), at(NOW)),
        Err(AccessTokenError::Jws(JwsError::KeySelection(
            KeySelectionError::UnknownKey {
                kid: Some("sk-9".to_owned())
            }
        )))
    );
}

#[test]
fn an_open_auth_publishes_the_keys_it_signs_with() {
    assert_eq!(open_auth().jwks(), signing_keys().jwks());
}

#[test]
fn an_open_auth_admits_a_caller_without_a_token_as_the_client_dev() {
    assert_eq!(
        open_auth().tokenless_client(at(NOW)),
        Some(AuthenticatedClient {
            identity: crate::cel::ClientIdentity {
                id: "dev".to_owned(),
                labels: std::collections::BTreeMap::new(),
            },
            expires_at: at(NOW + 100 * SECONDS_IN_A_YEAR),
        })
    );
}

#[test]
fn a_registered_auth_admits_no_caller_without_a_token() {
    assert_eq!(client_auth_with(clients()).tokenless_client(at(NOW)), None);
}

/// The wall time a step back of the host's clock leaves, a hundred seconds before `NOW`.
const STEPPED_BACK: u64 = NOW - 100;

#[tokio::test]
async fn a_token_requests_limits_are_decided_at_the_time_it_is_given_for_them_whatever_the_wall_time_says()
 {
    let auth = client_auth_with(clients());
    let limits = one_per_second();
    let request = secret_request("legacy-batch", "s3cr3t");
    auth.issue_token_on(&request, &limits, at(NOW), at(10), None)
        .await
        .unwrap();

    let refused = auth
        .issue_token_on(
            &request,
            &limits,
            at(STEPPED_BACK),
            at(10) + Duration::from_millis(500),
            None,
        )
        .await
        .unwrap_err();
    let admitted = auth
        .issue_token_on(&request, &limits, at(STEPPED_BACK), at(11), None)
        .await;

    assert_eq!(
        refused,
        TokenEndpointError::RateLimited(RateLimited {
            retry_after: Duration::from_millis(500)
        })
    );
    assert!(admitted.is_ok(), "{admitted:?}");
}

#[tokio::test]
async fn the_time_a_token_is_issued_at_is_the_wall_time_not_the_time_of_the_limits() {
    let auth = client_auth_with(clients());
    let limits = one_per_second();

    let issued = auth
        .issue_token_on(
            &secret_request("legacy-batch", "s3cr3t"),
            &limits,
            at(NOW),
            at(10),
            None,
        )
        .await
        .unwrap();

    assert!(
        auth.validate_access_token(issued.token.expose(), at(NOW))
            .is_ok()
    );
}

#[test]
fn a_client_auth_lists_the_clients_of_its_registry() {
    let auth = client_auth_with(clients());

    let ids: Vec<String> = auth
        .client_summaries()
        .into_iter()
        .map(|summary| summary.id)
        .collect();

    assert_eq!(ids, vec!["legacy-batch".to_owned(), WORKER.to_owned()]);
}

#[test]
fn an_auth_that_admits_anyone_lists_no_client() {
    assert_eq!(open_auth().client_summaries(), Vec::new());
}

const PARTNER: &str = "partner-gateway";
const TOKEN_ENDPOINT: &str = "https://ostrel.internal.acme.com/oauth2/token";

fn partner_key() -> TestKey {
    TestKey::ed25519(1)
}

fn partners() -> ClientRegistry {
    registry(vec![
        private_key_client(PARTNER, &partner_key()),
        secret_client("legacy-batch", "s3cr3t"),
        federated_client(WORKER, "k8s"),
    ])
}

fn client_auth_with_private_keys(registry: ClientRegistry) -> ClientAuth {
    let verifier = PrivateKeyJwt::new(
        TOKEN_ENDPOINT.to_owned(),
        "https://ostrel.internal.acme.com".to_owned(),
        &registry,
        |uri| panic!("no jwks_uri client expected, asked for {uri}"),
        JwksRefreshPolicy::new(Duration::from_mins(10), Duration::from_secs(30)).unwrap(),
    )
    .unwrap();
    client_auth_with(registry).with_private_key_jwt(verifier)
}

fn private_key_request(sub: &str, jti: &str) -> TokenRequest {
    let claims =
        json!({"iss": sub, "sub": sub, "aud": TOKEN_ENDPOINT, "exp": NOW + 60, "jti": jti});
    TokenRequest {
        grant_type: Some("client_credentials".to_owned()),
        client_assertion_type: Some(
            "urn:ietf:params:oauth:client-assertion-type:jwt-bearer".to_owned(),
        ),
        client_assertion: Some(ClientAssertion::new(
            partner_key().sign(&json!({"alg": "EdDSA", "kid": "pk-1"}), &claims),
        )),
        ..TokenRequest::default()
    }
}

#[tokio::test]
async fn a_private_key_jwt_assertion_buys_a_token_for_the_client_that_signed_it() {
    let auth = client_auth_with_private_keys(partners());
    let issued = auth
        .issue_token(
            &private_key_request(PARTNER, "j1"),
            &TokenEndpointLimits::default(),
            at(NOW),
        )
        .await
        .unwrap();
    let client = auth
        .validate_access_token(issued.token.expose(), at(NOW + 60))
        .unwrap();
    assert_eq!(client.identity.id, PARTNER);
    assert_eq!(client.expires_at, at(NOW + 900));
}

#[tokio::test]
async fn a_federated_assertion_still_goes_to_its_federation_entry() {
    let auth = client_auth_with_private_keys(partners());
    let issued = auth
        .issue_token(
            &assertion_request(WORKER),
            &TokenEndpointLimits::default(),
            at(NOW),
        )
        .await
        .unwrap();
    let client = auth
        .validate_access_token(issued.token.expose(), at(NOW + 60))
        .unwrap();
    assert_eq!(client.identity.id, WORKER);
}

#[tokio::test]
async fn a_replayed_private_key_assertion_is_an_invalid_client() {
    let auth = client_auth_with_private_keys(partners());
    let limits = TokenEndpointLimits::default();
    let request = private_key_request(PARTNER, "j1");
    auth.issue_token(&request, &limits, at(NOW)).await.unwrap();
    let error = auth
        .issue_token(&request, &limits, at(NOW + 1))
        .await
        .unwrap_err();
    assert_eq!(
        error,
        TokenEndpointError::PrivateKeyJwt(PrivateKeyJwtError::Replayed)
    );
    assert_eq!(error.oauth_error(), OAuthError::InvalidClient);
    assert_eq!(error.retry_after(), None);
}

#[tokio::test]
async fn an_assertion_whose_subject_is_not_its_issuer_is_an_invalid_client() {
    let auth = client_auth_with_private_keys(partners());
    let mut request = private_key_request(PARTNER, "j1");
    let claims = json!({"iss": PARTNER, "sub": "legacy-batch", "aud": TOKEN_ENDPOINT, "exp": NOW + 60, "jti": "j1"});
    request.client_assertion = Some(ClientAssertion::new(
        partner_key().sign(&json!({"alg": "EdDSA", "kid": "pk-1"}), &claims),
    ));
    let error = auth
        .issue_token(&request, &TokenEndpointLimits::default(), at(NOW))
        .await
        .unwrap_err();
    assert_eq!(
        error,
        TokenEndpointError::PrivateKeyJwt(PrivateKeyJwtError::SubjectMismatch)
    );
    assert_eq!(error.oauth_error(), OAuthError::InvalidClient);
}

#[tokio::test]
async fn a_client_with_a_secret_presenting_an_assertion_is_an_invalid_client() {
    let auth = client_auth_with_private_keys(partners());
    let error = auth
        .issue_token(
            &private_key_request("legacy-batch", "j1"),
            &TokenEndpointLimits::default(),
            at(NOW),
        )
        .await
        .unwrap_err();
    assert_eq!(
        error,
        TokenEndpointError::PrivateKeyJwt(PrivateKeyJwtError::Client(
            ClientLookupError::MethodNotAllowed {
                client_id: "legacy-batch".to_owned(),
                method: ClientAuthMethod::PrivateKeyJwt,
            }
        ))
    );
    assert_eq!(error.oauth_error(), OAuthError::InvalidClient);
}

#[tokio::test]
async fn a_private_key_client_presenting_a_secret_is_an_invalid_client() {
    let auth = client_auth_with_private_keys(partners());
    let error = auth
        .issue_token(
            &secret_request(PARTNER, "s3cr3t"),
            &TokenEndpointLimits::default(),
            at(NOW),
        )
        .await
        .unwrap_err();
    assert_eq!(
        error,
        TokenEndpointError::Client(ClientLookupError::MethodNotAllowed {
            client_id: PARTNER.to_owned(),
            method: ClientAuthMethod::ClientSecret,
        })
    );
    assert_eq!(error.oauth_error(), OAuthError::InvalidClient);
}

#[tokio::test]
async fn without_private_key_verification_configured_the_assertion_of_a_client_is_unknown_to_federation()
 {
    let auth = client_auth_with(partners());
    let error = auth
        .issue_token(
            &private_key_request(PARTNER, "j1"),
            &TokenEndpointLimits::default(),
            at(NOW),
        )
        .await
        .unwrap_err();
    assert_eq!(
        error,
        TokenEndpointError::Federation(FederationError::UnknownIssuer {
            issuer: PARTNER.to_owned()
        })
    );
    assert_eq!(error.oauth_error(), OAuthError::InvalidClient);
}

#[tokio::test]
async fn a_full_replay_cache_is_temporarily_unavailable_not_an_invalid_client() {
    let auth = client_auth_with_private_keys(partners());
    let verifier = auth.private_key_jwt.as_ref().unwrap();
    for index in 0..crate::client::JTI_CACHE_CAPACITY {
        verifier
            .jtis
            .admit(PARTNER, &format!("old-{index}"), at(NOW + 60), at(NOW))
            .unwrap();
    }
    let error = auth
        .issue_token(
            &private_key_request(PARTNER, "new"),
            &TokenEndpointLimits::default(),
            at(NOW),
        )
        .await
        .unwrap_err();
    assert_eq!(
        error,
        TokenEndpointError::PrivateKeyJwt(PrivateKeyJwtError::ReplayCacheFull)
    );
    assert_eq!(error.oauth_error(), OAuthError::TemporarilyUnavailable);
}

#[tokio::test]
async fn a_rate_limited_assertion_is_sent_again_after_the_wait_and_is_not_a_replay() {
    let auth = client_auth_with_private_keys(partners());
    let limits = one_per_second();
    auth.issue_token(&private_key_request(PARTNER, "j1"), &limits, at(NOW))
        .await
        .unwrap();
    let throttled = private_key_request(PARTNER, "j2");
    assert_eq!(
        auth.issue_token(&throttled, &limits, at(NOW))
            .await
            .unwrap_err(),
        TokenEndpointError::RateLimited(ONE_SECOND)
    );
    assert!(
        auth.issue_token(&throttled, &limits, at(NOW + 1))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn rate_limited_assertions_fill_no_slot_of_the_replay_cache() {
    let auth = client_auth_with_private_keys(partners());
    let limits = one_per_second();
    auth.issue_token(&private_key_request(PARTNER, "j0"), &limits, at(NOW))
        .await
        .unwrap();
    for index in 1..=50 {
        assert_eq!(
            auth.issue_token(
                &private_key_request(PARTNER, &format!("flood-{index}")),
                &limits,
                at(NOW)
            )
            .await
            .unwrap_err(),
            TokenEndpointError::RateLimited(ONE_SECOND)
        );
    }
    let verifier = auth.private_key_jwt.as_ref().unwrap();
    assert_eq!(verifier.jtis.live(at(NOW)), 1);
}

// ---- the throttles a whole token request is told to an observer as

fn observed_one_per_second() -> (TokenEndpointLimits, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let told = Arc::clone(&seen);
    let limits = one_per_second().observed_by(Arc::new(move |throttled| {
        told.lock().unwrap().push(format!("{throttled:?}"));
    }));
    (limits, seen)
}

#[tokio::test]
async fn a_registered_client_over_its_limit_is_told_once_for_each_refused_request_and_a_bad_secret_is_told_never()
 {
    let auth = client_auth_with(clients());
    let (limits, seen) = observed_one_per_second();
    auth.issue_token(&secret_request("legacy-batch", "s3cr3t"), &limits, at(NOW))
        .await
        .unwrap();
    assert!(
        seen.lock().unwrap().is_empty(),
        "an admitted request is no throttle"
    );

    for _ in 0..2 {
        assert_eq!(
            auth.issue_token(&secret_request("legacy-batch", "s3cr3t"), &limits, at(NOW))
                .await
                .unwrap_err(),
            TokenEndpointError::RateLimited(ONE_SECOND)
        );
    }
    auth.issue_token(&secret_request("other-batch", "wrong"), &limits, at(NOW))
        .await
        .unwrap_err();

    assert_eq!(
        *seen.lock().unwrap(),
        [r#"Client("legacy-batch")"#, r#"Client("legacy-batch")"#]
    );
}

#[tokio::test]
async fn an_open_auth_that_limits_a_client_id_tells_the_observer_once_for_the_refused_request() {
    let auth = open_auth();
    let (limits, seen) = observed_one_per_second();
    auth.issue_token(&id_only_request(Some("busy")), &limits, at(NOW))
        .await
        .unwrap();

    auth.issue_token(&id_only_request(Some("busy")), &limits, at(NOW))
        .await
        .unwrap_err();

    assert_eq!(*seen.lock().unwrap(), [r#"Client("busy")"#]);
}
