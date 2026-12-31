//! The client auth of a node: the signing keys and the client registry its secrets hold.

use std::sync::Arc;

use crate::config_check::refresh_policy;
use ostrel_auth::client::{
    AccessTokenSettings, AccessTokenSettingsError, AccessTokens, ClientAuth, ClientRegistry,
    ClientRegistryError, FetchKeySet, HttpJwksFetcher, JwksCache, JwksFetcherBuildError,
    JwksRefreshPolicyError, JwksSource, PrivateKeyJwt, SigningKeySet, SigningKeysError,
    ThrottleObserver, TokenLimitsRefused, expand_clients_files, read_clients_file,
};
use ostrel_auth::client::{Federation, TokenEndpointLimits};
use ostrel_config::{ClusterConfig, JwksConfig, SecretResolutionError, SecretSource};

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
    #[error("auth.client.clients: the key set of a jwks_uri cannot be fetched: {0}")]
    KeySetFetcher(#[from] JwksFetcherBuildError),
    #[error("auth.user.jwks: {0}")]
    KeySetRefresh(#[from] JwksRefreshPolicyError),
}

/// The client auth of a node, with the token endpoint's limits every Listener and the control port share.
pub struct ClientAuthentication {
    pub auth: Arc<ClientAuth>,
    pub limits: Arc<TokenEndpointLimits>,
}

impl ClientAuthentication {
    /// The digest of every registered Client's entry, by id, which the config hash covers.
    pub fn client_digests(&self) -> std::collections::BTreeMap<String, String> {
        self.auth.client_digests()
    }

    /// The key-set caches a node warms before it is ready: those of the Clients that registered a `jwks_uri`.
    pub fn warmup_targets(&self) -> Vec<(String, Arc<JwksCache>)> {
        self.auth.private_key_jwt_warmup_targets()
    }
}

/// How many tokens a node keeps. The conversion cannot fail on a supported target; `unwrap_or_default` is a
/// formality that would yield a cache that keeps nothing.
pub fn verified_cache_entries(config: &ClusterConfig) -> usize {
    usize::try_from(config.auth.token_cache.capacity).unwrap_or_default()
}

/// Reads the signing keys and the client registry, which is what makes a node able to issue and validate
/// access tokens. A cluster that configured no client auth gets none, and its Listeners accept no Client. Its
/// token limits tell `throttled` of each request they refuse.
pub fn client_auth(
    config: &ClusterConfig,
    secrets: &SecretSource<'_>,
    federation: Federation,
    throttled: ThrottleObserver,
) -> Result<Option<ClientAuthentication>, ClientAuthUnavailable> {
    let Some(client) = &config.auth.client else {
        return Ok(None);
    };
    let limits = TokenEndpointLimits::from_config(client)?.observed_by(throttled);
    let keys = client
        .signing_keys
        .resolve(secrets)
        .map_err(ClientAuthUnavailable::SigningKeysUnreadable)?;
    let keys = SigningKeySet::from_json(keys.expose())?;
    let registry = ClientRegistry::load(client, expand_clients_files, read_clients_file, secrets)?;
    let settings = AccessTokenSettings::from_config(client, &config.cluster.name)?;
    let jwks = config
        .auth
        .user
        .as_ref()
        .map_or_else(JwksConfig::default, |user| user.jwks.clone());
    let private_key_jwt = PrivateKeyJwt::new(
        client.token_endpoint(),
        client.issuer.clone(),
        &registry,
        |uri| key_set_fetcher(uri, &jwks),
        refresh_policy(&jwks)?,
    )?;
    Ok(Some(ClientAuthentication {
        auth: Arc::new(
            ClientAuth::new(
                registry,
                AccessTokens::new(settings, keys)
                    .with_verified_cache(verified_cache_entries(config)),
                federation,
            )
            .with_private_key_jwt(private_key_jwt),
        ),
        limits: Arc::new(limits),
    }))
}

/// The fetcher of the key set at a Client's `jwks_uri`. Building one fetches nothing.
fn key_set_fetcher(uri: &str, jwks: &JwksConfig) -> Result<FetchKeySet, JwksFetcherBuildError> {
    let fetcher = HttpJwksFetcher::new(
        JwksSource {
            issuer: uri.to_owned(),
            jwks_uri: Some(uri.to_owned()),
            ca_certificate_pem: None,
            bearer_token_file: None,
        },
        jwks.fetch_timeout.as_duration(),
    )?;
    Ok(fetcher.into_fetch_key_set())
}

#[cfg(test)]
#[path = "auth_test.rs"]
mod auth_test;
