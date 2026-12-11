//! Client access tokens a scenario signs itself, with the instants it chooses.
//!
//! A node checks the tokens of its callers and responders against the wall clock, which no scenario moves. A
//! scenario that needs a token to be valid, or to have expired, at a given moment signs it for that moment with
//! the cluster's own signing keys instead of waiting for the moment to come.

use std::collections::BTreeMap;
use std::io;
use std::time::{Duration, SystemTime};

use ostrel_auth::client::{
    AccessTokenSettings, AccessTokens, ClientRegistry, IssuedAccessToken, SigningKeySet,
};
use ostrel_config::{
    ClientAuthConfig, ClientEntry, ClientMethods, ConfigDuration, SecretRef, SecretSource,
};
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::config_options::ConfigOptions;

/// The issuer every cluster's config names for its client tokens.
const CLIENT_ISSUER: &str = "https://ostrel.e2e.invalid";

/// Signs tokens for the clients of one cluster.
pub(crate) struct TokenIssuer {
    tokens: AccessTokens,
    registry: ClientRegistry,
}

impl TokenIssuer {
    /// The issuer of `cluster`, started with `options`, whose tokens live `lifetime` (whole seconds).
    pub(crate) fn of(
        cluster: &Cluster,
        options: &ConfigOptions,
        lifetime: Duration,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let config = ClientAuthConfig {
            issuer: CLIENT_ISSUER.to_owned(),
            token_endpoint: None,
            audience: None,
            token_ttl: ConfigDuration::from_secs(lifetime.as_secs()),
            token_rate_per_second: 20,
            token_burst: 40,
            signing_keys: SecretRef::Env("UNUSED".to_owned()),
            federation: Vec::new(),
            clients: options
                .clients
                .iter()
                .map(|client| ClientEntry {
                    id: client.id.clone(),
                    enabled: true,
                    labels: BTreeMap::new(),
                    methods: ClientMethods::default(),
                })
                .collect(),
            clients_files: Vec::new(),
        };
        let no_secrets = SecretSource {
            env_var: &|_| None,
            read_file: &|_| Err(io::Error::other("no secret files in scenarios")),
        };
        let registry = ClientRegistry::load(
            &config,
            |_| Ok(Vec::new()),
            |_| Err(io::Error::other("no registry files in scenarios")),
            &no_secrets,
        )?;
        let keys = SigningKeySet::from_json(options.signing_keys_json().as_bytes())?;
        let settings = AccessTokenSettings::from_config(&config, cluster.cluster_name())?;
        Ok(Self {
            tokens: AccessTokens::new(settings, keys),
            registry,
        })
    }

    /// The token `client` is issued at `at`.
    pub(crate) fn issued_at(
        &self,
        client: &str,
        at: SystemTime,
    ) -> Result<IssuedAccessToken, Box<dyn std::error::Error>> {
        let registered = self
            .registry
            .get(client)
            .ok_or_else(|| format!("the cluster has no client `{client}`"))?;
        Ok(self.tokens.issue(registered, at)?)
    }

    /// A token that expired `ago` before now.
    pub(crate) fn expired(
        &self,
        client: &str,
        lifetime: Duration,
        ago: Duration,
    ) -> Result<IssuedAccessToken, Box<dyn std::error::Error>> {
        self.issued_at(client, SystemTime::now() - lifetime - ago)
    }
}
