use serde::{Deserialize, Serialize};

use super::{
    AuditConfig, AuthConfig, BackendConfig, CapsConfig, ClientSecretHash, ControlConfig,
    CryptoConfig, DefaultsConfig, GroupsConfig, HousekeepingConfig, ListenerConfig, MetadataConfig,
    NodeConfig, ObservabilityConfig, OpsConfig, QuotaConfig, RegistryConfig, RespondersConfig,
    SdkConfig, TenancyConfig,
};
use crate::{ParseError, SecretRef};

/// The cluster config file, with every default applied. Only what parsing must reject is rejected here;
/// rules that span fields or sections belong to structural validation.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClusterConfig {
    pub cluster: ClusterIdentity,
    #[serde(default)]
    pub node: NodeConfig,
    pub backend: BackendConfig,
    pub listeners: Vec<ListenerConfig>,
    #[serde(default)]
    pub control: ControlConfig,
    #[serde(default)]
    pub ops: OpsConfig,
    #[serde(default)]
    pub responders: RespondersConfig,
    #[serde(default)]
    pub defaults: DefaultsConfig,
    #[serde(default)]
    pub caps: CapsConfig,
    #[serde(default)]
    pub groups: GroupsConfig,
    #[serde(default)]
    pub tenancy: TenancyConfig,
    #[serde(default)]
    pub metadata: MetadataConfig,
    #[serde(default)]
    pub auth: AuthConfig,
    #[serde(default)]
    pub registry: RegistryConfig,
    #[serde(default)]
    pub quotas: Vec<QuotaConfig>,
    #[serde(default)]
    pub crypto: CryptoConfig,
    #[serde(default)]
    pub observability: ObservabilityConfig,
    #[serde(default)]
    pub audit: AuditConfig,
    #[serde(default)]
    pub housekeeping: HousekeepingConfig,
    #[serde(default)]
    pub sdk: SdkConfig,
}

/// `cluster`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClusterIdentity {
    /// Appears in tokens (default `aud`), metrics and the UI.
    pub name: String,
}

/// A secret reference together with the config key it was set under, e.g. `backend.redis.url`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedSecretRef<'a> {
    pub key: String,
    pub reference: &'a SecretRef,
}

impl ClusterConfig {
    pub fn from_yaml(yaml: &str) -> Result<Self, ParseError> {
        crate::yaml::from_yaml_str(yaml)
    }

    /// Every secret reference in the config, section by section in file order.
    pub fn secret_references(&self) -> Vec<NamedSecretRef<'_>> {
        let mut candidates: Vec<(String, Option<&SecretRef>)> = Vec::new();
        if let Some(redis) = &self.backend.redis {
            match redis.endpoints.as_slice() {
                [endpoint] if !endpoint.sets_options() => {
                    candidates.push(("backend.redis.url".to_owned(), Some(&endpoint.url)));
                }
                shards => {
                    for (index, endpoint) in shards.iter().enumerate() {
                        let shard = format!("backend.redis.shards[{index}]");
                        candidates.push((format!("{shard}.url"), Some(&endpoint.url)));
                        let password = endpoint
                            .sentinel
                            .as_ref()
                            .and_then(|sentinel| sentinel.password.as_ref());
                        candidates.push((format!("{shard}.sentinel.password"), password));
                        let client_key = endpoint
                            .tls
                            .as_ref()
                            .and_then(|tls| tls.client_cert.as_ref())
                            .map(|client| &client.key);
                        candidates.push((format!("{shard}.tls.client_cert.key"), client_key));
                    }
                }
            }
            let sentinel_password = redis
                .sentinel
                .as_ref()
                .and_then(|sentinel| sentinel.password.as_ref());
            candidates.push((
                "backend.redis.sentinel.password".to_owned(),
                sentinel_password,
            ));
            let client_key = redis.tls.client_cert.as_ref().map(|client| &client.key);
            candidates.push(("backend.redis.tls.client_cert.key".to_owned(), client_key));
        }
        if let Some(postgres) = &self.backend.postgres {
            candidates.push(("backend.postgres.url".to_owned(), Some(&postgres.url)));
            let client_key = postgres.tls.client_cert.as_ref().map(|client| &client.key);
            candidates.push((
                "backend.postgres.tls.client_cert.key".to_owned(),
                client_key,
            ));
            candidates.push((
                "backend.postgres.notifications.url".to_owned(),
                postgres.notifications.url.as_ref(),
            ));
        }
        candidates.push((
            "control.session.cookie_key".to_owned(),
            self.control.session.cookie_key.as_ref(),
        ));
        if let Some(client) = &self.auth.client {
            candidates.push((
                "auth.client.signing_keys".to_owned(),
                Some(&client.signing_keys),
            ));
            for (index, entry) in client.clients.iter().enumerate() {
                if let Some(ClientSecretHash::Reference(reference)) = entry
                    .methods
                    .client_secret
                    .as_ref()
                    .map(|method| &method.hash)
                {
                    candidates.push((
                        format!("auth.client.clients[{index}].methods.client_secret.hash"),
                        Some(reference),
                    ));
                }
            }
        }
        let ui_client_secret = self
            .auth
            .control
            .as_ref()
            .and_then(|control| control.ui.as_ref())
            .and_then(|ui| ui.client_secret.as_ref());
        candidates.push(("auth.control.ui.client_secret".to_owned(), ui_client_secret));
        let static_keys = self
            .crypto
            .payload_encryption
            .static_keys
            .as_ref()
            .map(|static_keys| &static_keys.keys);
        candidates.push((
            "crypto.payload_encryption.static.keys".to_owned(),
            static_keys,
        ));
        let otlp_headers = self
            .observability
            .otlp
            .as_ref()
            .and_then(|otlp| otlp.headers.as_ref());
        candidates.push(("observability.otlp.headers".to_owned(), otlp_headers));
        candidates
            .into_iter()
            .filter_map(|(key, reference)| {
                reference.map(|reference| NamedSecretRef { key, reference })
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "cluster_test.rs"]
mod cluster_test;
