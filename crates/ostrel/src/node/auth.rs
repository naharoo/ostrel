//! The client auth of a node: the signing keys and the client registry its secrets hold.

use std::sync::Arc;

use ostrel_auth::client::{
    AccessTokenSettings, AccessTokenSettingsError, AccessTokens, ClientAuth, ClientRegistry,
    ClientRegistryError, SigningKeySet, SigningKeysError, TokenLimitsRefused, expand_clients_files,
    read_clients_file,
};
use ostrel_auth::client::{Federation, TokenEndpointLimits};
use ostrel_config::{ClusterConfig, SecretResolutionError, SecretSource};

/// Why a node cannot authenticate the Clients its config describes.
#[derive(Debug, thiserror::Error)]
pub enum ClientAuthUnavailable {
    #[error("auth.client.signing_keys: {0}")]
    SigningKeysUnreadable(SecretResolutionError),
    #[error("auth.client.signing_keys: {0}")]
    SigningKeys(#[from] SigningKeysError),
    #[error("auth.client.clients: {0}")]
    Registry(#[from] ClientRegistryError),
    #[error("auth.client: {0}")]
    AccessTokens(#[from] AccessTokenSettingsError),
    #[error("auth.client: {0}")]
    TokenLimits(#[from] TokenLimitsRefused),
}

/// The client auth of a node, with the token endpoint's limits every Listener and the control port share.
pub struct ClientAuthentication {
    pub auth: Arc<ClientAuth>,
    pub limits: Arc<TokenEndpointLimits>,
}

/// Reads the signing keys and the client registry, which is what makes a node able to issue and validate
/// access tokens. A cluster that configured no client auth gets none, and its Listeners accept no Client.
pub fn client_auth(
    config: &ClusterConfig,
    secrets: &SecretSource<'_>,
    federation: Federation,
) -> Result<Option<ClientAuthentication>, ClientAuthUnavailable> {
    let Some(client) = &config.auth.client else {
        return Ok(None);
    };
    let limits = TokenEndpointLimits::from_config(client)?;
    let keys = client
        .signing_keys
        .resolve(secrets)
        .map_err(ClientAuthUnavailable::SigningKeysUnreadable)?;
    let keys = SigningKeySet::from_json(keys.expose())?;
    let registry = ClientRegistry::load(client, expand_clients_files, read_clients_file, secrets)?;
    let settings = AccessTokenSettings::from_config(client, &config.cluster.name)?;
    Ok(Some(ClientAuthentication {
        auth: Arc::new(ClientAuth::new(
            registry,
            AccessTokens::new(settings, keys),
            federation,
        )),
        limits: Arc::new(limits),
    }))
}

#[cfg(test)]
#[path = "auth_test.rs"]
mod auth_test;
