use ostrel_config::ClientAuthConfig;
use serde_json::{Value, json};

use super::token_request::CLIENT_CREDENTIALS_GRANT;
use crate::jwt::DEFAULT_ACCEPTED_ALGORITHMS;

pub use ostrel_config::TOKEN_ENDPOINT_PATH;
pub const AUTHORIZATION_SERVER_METADATA_PATH: &str = "/.well-known/oauth-authorization-server";
/// Serves the same document as [`AUTHORIZATION_SERVER_METADATA_PATH`]: Ostrel issues no ID tokens.
pub const OPENID_CONFIGURATION_PATH: &str = "/.well-known/openid-configuration";
pub const JWKS_PATH: &str = "/.well-known/jwks.json";

/// The URL of the token endpoint as a listener bound to `host` and `port` serves it: what a client that addresses
/// the listener by its bind address posts to. A listener bound to a wildcard address has no URL a client uses, so
/// this one names no audience in practice; the `Host` header is never read, as the sender of a request chooses it.
pub fn token_endpoint_url_of_listener(secure: bool, host: &str, port: u16) -> String {
    let scheme = if secure { "https" } else { "http" };
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    format!("{scheme}://{authority}{TOKEN_ENDPOINT_PATH}")
}

/// `private_key_jwt` names the request form of client assertions, which federated assertions use too.
const TOKEN_ENDPOINT_AUTH_METHODS: [&str; 3] = [
    "client_secret_basic",
    "client_secret_post",
    "private_key_jwt",
];

/// The RFC 8414 authorization server metadata of Ostrel's client auth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorizationServerMetadata {
    issuer: String,
    token_endpoint: String,
    jwks_uri: String,
}

impl AuthorizationServerMetadata {
    /// The JWKS is published under the issuer, as the token endpoint is by default.
    pub fn from_config(config: &ClientAuthConfig) -> Self {
        Self {
            issuer: config.issuer.clone(),
            token_endpoint: config.token_endpoint(),
            jwks_uri: format!("{}{JWKS_PATH}", config.issuer.trim_end_matches('/')),
        }
    }

    pub fn document(&self) -> Value {
        let algorithms: Vec<&str> = DEFAULT_ACCEPTED_ALGORITHMS
            .iter()
            .map(|algorithm| algorithm.name())
            .collect();
        json!({
            "issuer": self.issuer,
            "token_endpoint": self.token_endpoint,
            "jwks_uri": self.jwks_uri,
            "response_types_supported": [],
            "grant_types_supported": [CLIENT_CREDENTIALS_GRANT],
            "token_endpoint_auth_methods_supported": TOKEN_ENDPOINT_AUTH_METHODS,
            "token_endpoint_auth_signing_alg_values_supported": algorithms,
        })
    }
}

#[cfg(test)]
#[path = "metadata_test.rs"]
mod metadata_test;
