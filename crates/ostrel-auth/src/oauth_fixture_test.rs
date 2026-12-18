//! These tests pass on arrival: the fixture moved here from the two edges, whose tests exercised it.

use serde_json::Value;

use super::*;
use crate::client::{ClientAssertion, ClientSecret, TokenEndpointLimits, TokenRequest};

fn secret_request(client_id: &str, secret: &str) -> TokenRequest {
    TokenRequest {
        grant_type: Some("client_credentials".to_owned()),
        client_id: Some(client_id.to_owned()),
        client_secret: Some(ClientSecret::new(secret.to_owned())),
        ..TokenRequest::default()
    }
}

fn assertion_request(assertion: String) -> TokenRequest {
    TokenRequest {
        grant_type: Some("client_credentials".to_owned()),
        client_assertion_type: Some(
            "urn:ietf:params:oauth:client-assertion-type:jwt-bearer".to_owned(),
        ),
        client_assertion: Some(ClientAssertion::new(assertion)),
        ..TokenRequest::default()
    }
}

#[test]
fn the_fixture_publishes_the_keys_it_says_it_does() {
    assert_eq!(client_auth().jwks(), expected_jwks());
}

#[tokio::test]
async fn the_secret_clients_authenticate_with_s3cr3t_and_the_disabled_one_does_not() {
    let auth = client_auth();
    let limits = TokenEndpointLimits::default();

    let legacy = auth
        .issue_token(&secret_request("legacy-batch", "s3cr3t"), &limits, at(NOW))
        .await;
    let retired = auth
        .issue_token(&secret_request("retired-batch", "s3cr3t"), &limits, at(NOW))
        .await;
    let wrong = auth
        .issue_token(&secret_request("legacy-batch", "wrong"), &limits, at(NOW))
        .await;

    assert!(legacy.is_ok());
    assert_eq!(
        retired.err().map(|refused| refused.oauth_error()),
        Some(crate::client::OAuthError::InvalidClient)
    );
    assert_eq!(
        wrong.err().map(|refused| refused.oauth_error()),
        Some(crate::client::OAuthError::InvalidClient)
    );
}

#[tokio::test]
async fn the_partner_authenticates_with_an_assertion_of_its_key_and_a_replay_is_refused() {
    let auth = client_auth();
    let limits = TokenEndpointLimits::default();
    let assertion = partner_assertion("jti-1", PARTNER_SEED);

    let first = auth
        .issue_token(&assertion_request(assertion.clone()), &limits, at(NOW))
        .await;
    let replay = auth
        .issue_token(&assertion_request(assertion), &limits, at(NOW))
        .await;
    let other_key = auth
        .issue_token(
            &assertion_request(partner_assertion("jti-2", PARTNER_SEED + 1)),
            &limits,
            at(NOW),
        )
        .await;

    assert!(first.is_ok());
    assert_eq!(
        replay.err().map(|refused| refused.oauth_error()),
        Some(crate::client::OAuthError::InvalidClient)
    );
    assert_eq!(
        other_key.err().map(|refused| refused.oauth_error()),
        Some(crate::client::OAuthError::InvalidClient)
    );
}

#[test]
fn the_config_names_the_three_clients_and_the_issuer() {
    let config = client_auth_config();

    assert_eq!(config.issuer, ISSUER);
    assert_eq!(
        config
            .clients
            .iter()
            .map(|client| (client.id.as_str(), client.enabled))
            .collect::<Vec<_>>(),
        [
            ("legacy-batch", true),
            ("retired-batch", false),
            (PARTNER, true)
        ]
    );
    assert!(matches!(expected_jwks(), Value::Object(_)));
}
