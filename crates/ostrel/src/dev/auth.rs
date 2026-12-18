//! The client auth and the control auth of a dev node, which admit everyone.

use std::sync::Arc;

use ostrel_auth::client::{
    AccessTokenSettings, AccessTokenSettingsError, AccessTokens, ClientAuth, KeygenError,
    SigningKeySet, SigningKeyStatus, SigningKeysError, ThrottleObserver, TokenEndpointLimits,
    TokenSigningAlgorithm, generate_signing_key,
};
use ostrel_auth::control::ControlAuth;
use ostrel_auth::token_issuers::TokenIssuers;
use ostrel_auth::user_auth::UserAuth;
use ostrel_config::ClientAuthConfig;

use crate::keygen::document_of_one_key;
use crate::node::auth::ClientAuthentication;

/// Why a dev node cannot admit the Clients that ask.
#[derive(Debug, PartialEq, thiserror::Error)]
pub enum DevAuthUnavailable {
    #[error("auth.client: {0}")]
    Settings(#[from] AccessTokenSettingsError),
    #[error("the signing key of this dev node cannot be generated: {0}")]
    Keygen(#[from] KeygenError),
    #[error("the signing key of this dev node cannot be read back: {0}")]
    Keys(#[from] SigningKeysError),
}

/// Client auth that issues a token to any `client_id` and admits a caller with no token, signing with a key
/// generated for this start alone: a token of an earlier start is refused.
pub fn client_auth(
    config: &ClientAuthConfig,
    cluster_name: &str,
    throttled: ThrottleObserver,
) -> Result<ClientAuthentication, DevAuthUnavailable> {
    let settings = AccessTokenSettings::from_config(config, cluster_name)?;
    let key = generate_signing_key(TokenSigningAlgorithm::EdDsa, SigningKeyStatus::Active)?;
    let keys = SigningKeySet::from_json(document_of_one_key(&key.to_json()).as_bytes())?;
    Ok(ClientAuthentication {
        auth: Arc::new(ClientAuth::open_to_anyone(AccessTokens::new(
            settings, keys,
        ))),
        limits: Arc::new(TokenEndpointLimits::default().observed_by(throttled)),
    })
}

/// User auth that reads the claims of a token nobody signed: the user is what the mapping of the configured issuer
/// the token names makes of its claims, and whoever its `sub` names where no configured issuer is named.
pub(crate) fn user_auth(configured: Option<TokenIssuers>) -> UserAuth {
    UserAuth::unverified_claims(configured)
}

/// Control auth that makes an admin of any bearer token.
pub fn control_auth() -> ControlAuth {
    ControlAuth::open_to_anyone()
}

#[cfg(test)]
#[path = "auth_test.rs"]
mod auth_test;
