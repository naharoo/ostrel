use serde_json::json;

use super::*;
use crate::test_support::client_auth_config;

#[test]
fn the_document_lists_the_endpoints_grants_methods_and_assertion_algorithms() {
    let metadata = AuthorizationServerMetadata::from_config(&client_auth_config(Vec::new()));
    assert_eq!(
        metadata.document(),
        json!({
            "issuer": "https://ostrel.internal.acme.com",
            "token_endpoint": "https://ostrel.internal.acme.com/oauth2/token",
            "jwks_uri": "https://ostrel.internal.acme.com/.well-known/jwks.json",
            "response_types_supported": [],
            "grant_types_supported": ["client_credentials"],
            "token_endpoint_auth_methods_supported": [
                "client_secret_basic",
                "client_secret_post",
                "private_key_jwt"
            ],
            "token_endpoint_auth_signing_alg_values_supported": ["RS256", "PS256", "ES256", "EdDSA"],
        })
    );
}

#[test]
fn a_configured_token_endpoint_replaces_the_default() {
    let mut config = client_auth_config(Vec::new());
    config.token_endpoint = Some("https://edge.acme.com/token".to_owned());
    let document = AuthorizationServerMetadata::from_config(&config).document();
    assert_eq!(document["token_endpoint"], "https://edge.acme.com/token");
    assert_eq!(document["issuer"], "https://ostrel.internal.acme.com");
}

#[test]
fn the_jwks_uri_does_not_double_a_trailing_slash_of_the_issuer() {
    let mut config = client_auth_config(Vec::new());
    config.issuer = "https://ostrel.internal.acme.com/".to_owned();
    let document = AuthorizationServerMetadata::from_config(&config).document();
    assert_eq!(
        document["jwks_uri"],
        "https://ostrel.internal.acme.com/.well-known/jwks.json"
    );
    assert_eq!(document["issuer"], "https://ostrel.internal.acme.com/");
}

#[test]
fn the_jwks_uri_keeps_a_path_of_the_issuer() {
    let mut config = client_auth_config(Vec::new());
    config.issuer = "https://acme.com/ostrel".to_owned();
    let document = AuthorizationServerMetadata::from_config(&config).document();
    assert_eq!(
        document["jwks_uri"],
        "https://acme.com/ostrel/.well-known/jwks.json"
    );
    assert_eq!(
        document["token_endpoint"],
        "https://acme.com/ostrel/oauth2/token"
    );
}

#[test]
fn the_endpoint_paths_are_the_specified_ones() {
    assert_eq!(TOKEN_ENDPOINT_PATH, "/oauth2/token");
    assert_eq!(
        AUTHORIZATION_SERVER_METADATA_PATH,
        "/.well-known/oauth-authorization-server"
    );
    assert_eq!(
        OPENID_CONFIGURATION_PATH,
        "/.well-known/openid-configuration"
    );
    assert_eq!(JWKS_PATH, "/.well-known/jwks.json");
}

#[test]
fn a_listener_serves_the_token_endpoint_at_its_scheme_and_bind_address() {
    assert_eq!(
        token_endpoint_url_of_listener(true, "10.0.0.5", 8443),
        "https://10.0.0.5:8443/oauth2/token"
    );
    assert_eq!(
        token_endpoint_url_of_listener(false, "localhost", 7777),
        "http://localhost:7777/oauth2/token"
    );
}

#[test]
fn an_ipv6_bind_address_is_bracketed() {
    assert_eq!(
        token_endpoint_url_of_listener(true, "::1", 8443),
        "https://[::1]:8443/oauth2/token"
    );
}
