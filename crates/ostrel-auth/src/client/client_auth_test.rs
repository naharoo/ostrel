use std::time::Duration;

use serde_json::json;

use super::*;
use crate::cel::{CelCompiler, CelLimits};
use crate::client::{
    AccessTokenSettings, AccessTokens, BasicCredentials, ClientAssertion, ClientLookupError,
    ClientRegistry, ClientSecret, Federation, FederationError, IssueError, JwksRefreshPolicy,
    OAuthError, SigningKeySet, TokenRequest, TokenRequestError,
};
use crate::test_support::{
    FakeFetcher, K8S_ISSUER, TestKey, at, federated_client, k8s_federation_entry, registry,
    secret_client,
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
        .issue_token(&secret_request("legacy-batch", "s3cr3t"), at(NOW))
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
        .issue_token(&assertion_request(WORKER), at(NOW))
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
        .issue_token(&secret_request("legacy-batch", "guess"), at(NOW))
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
        .issue_token(&assertion_request("alice"), at(NOW))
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
        .issue_token(&request, at(NOW))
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
        .issue_token(&secret_request("legacy-batch", "s3cr3t"), at(NOW))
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
