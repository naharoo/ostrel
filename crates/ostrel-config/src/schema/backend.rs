use std::path::PathBuf;

use serde::de::IgnoredAny;
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::secret::{SecretKeys, deserialize_checked, serialize_optional_secret, serialize_secret};
use crate::{ConfigDuration, HostPort, KeyPrefix, SecretRef, SecretReferenceError};

/// `backend`: which Backend adapter holds the cluster's shared state.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BackendConfig {
    pub kind: BackendKind,
    #[serde(default)]
    pub redis: Option<RedisConfig>,
    #[serde(default)]
    pub postgres: Option<PostgresConfig>,
}

config_enum! {
    pub enum BackendKind {
        Memory = "memory",
        Redis = "redis",
        Postgres = "postgres",
    }
}

/// `backend.postgres`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostgresConfig {
    pub url: SecretRef,
    pub schema: String,
    pub pool_size: u32,
    pub command_timeout: ConfigDuration,
    pub tls: BackendTlsConfig,
    pub notifications: PostgresNotificationsConfig,
}

/// `backend.postgres.notifications`.
///
/// Two configs are equal when they hold the same effective values: a file that writes the default
/// `connections` and one that leaves it out are the same config, which is what lets the served rendering,
/// where the default is written out, read back as equal.
#[derive(Debug, Clone)]
pub struct PostgresNotificationsConfig {
    pub enabled: bool,
    pub url: Option<SecretRef>,
    /// What the file wrote; `None` is the default, which [`Self::connections`] reads.
    pub connections: Option<u32>,
}

impl PartialEq for PostgresNotificationsConfig {
    fn eq(&self, other: &Self) -> bool {
        self.enabled == other.enabled
            && self.url == other.url
            && self.connections() == other.connections()
    }
}

impl Eq for PostgresNotificationsConfig {}

impl PostgresNotificationsConfig {
    const DEFAULT_CONNECTIONS: u32 = 1;

    /// The `LISTEN` connections a node holds.
    pub fn connections(&self) -> u32 {
        self.connections.unwrap_or(Self::DEFAULT_CONNECTIONS)
    }
}

/// `backend.redis`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedisConfig {
    /// The Redis servers, one per shard in the order of the shard list; the plain `url` keys name exactly one.
    pub endpoints: Vec<RedisEndpoint>,
    pub mode: RedisMode,
    pub sentinel: Option<SentinelConfig>,
    pub tls: BackendTlsConfig,
    pub key_prefix: KeyPrefix,
    pub pool_size: u32,
    pub pubsub_connections: u32,
    pub command_timeout: ConfigDuration,
}

/// One shard of `backend.redis`: where it is, and the options that identify and connect to it where they differ from
/// the section's. Options that carry protocol semantics (`command_timeout`, `key_prefix`, `pubsub_connections`) are the
/// section's alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedisEndpoint {
    pub url: SecretRef,
    pub mode: Option<RedisMode>,
    pub sentinel: Option<SentinelConfig>,
    pub tls: Option<BackendTlsConfig>,
    pub pool_size: Option<u32>,
}

impl RedisEndpoint {
    /// An endpoint that takes every option from the section.
    pub fn new(url: SecretRef) -> Self {
        Self {
            url,
            mode: None,
            sentinel: None,
            tls: None,
            pool_size: None,
        }
    }

    pub(crate) fn sets_options(&self) -> bool {
        self.mode.is_some()
            || self.sentinel.is_some()
            || self.tls.is_some()
            || self.pool_size.is_some()
    }
}

/// The options of one shard of `backend.redis` after its own have replaced the section's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RedisShardOptions<'a> {
    pub mode: RedisMode,
    pub sentinel: Option<&'a SentinelConfig>,
    pub tls: &'a BackendTlsConfig,
    pub pool_size: u32,
}

impl RedisConfig {
    /// What `endpoint` connects with: its own `mode`, `sentinel`, `tls` and `pool_size` where it sets them, the
    /// section's where it does not. A section is replaced whole, never merged key by key.
    pub fn options_of<'a>(&'a self, endpoint: &'a RedisEndpoint) -> RedisShardOptions<'a> {
        RedisShardOptions {
            mode: endpoint.mode.unwrap_or(self.mode),
            sentinel: endpoint.sentinel.as_ref().or(self.sentinel.as_ref()),
            tls: endpoint.tls.as_ref().unwrap_or(&self.tls),
            pool_size: endpoint.pool_size.unwrap_or(self.pool_size),
        }
    }
}

config_enum! {
    #[derive(Default)]
    pub enum RedisMode {
        #[default]
        Standalone = "standalone",
        Sentinel = "sentinel",
    }
}

/// `backend.redis.sentinel`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentinelConfig {
    pub master_name: String,
    pub nodes: Vec<HostPort>,
    pub password: Option<SecretRef>,
}

/// `backend.redis.tls` and `backend.postgres.tls`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct BackendTlsConfig {
    pub enabled: bool,
    pub ca_file: Option<PathBuf>,
    pub client_cert: Option<BackendClientCertConfig>,
    pub insecure_skip_verify: bool,
}

/// `backend.<kind>.tls.client_cert`: the certificate chain a node presents to the Backend, and its private key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendClientCertConfig {
    pub cert_file: PathBuf,
    pub key: SecretRef,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct PostgresKeys {
    url: Option<IgnoredAny>,
    url_env: Option<String>,
    url_file: Option<PathBuf>,
    schema: String,
    pool_size: u32,
    command_timeout: ConfigDuration,
    tls: BackendTlsConfig,
    notifications: PostgresNotificationsConfig,
}

impl Default for PostgresKeys {
    fn default() -> Self {
        Self {
            url: None,
            url_env: None,
            url_file: None,
            schema: "ostrel".to_owned(),
            pool_size: 16,
            command_timeout: ConfigDuration::from_secs(2),
            tls: BackendTlsConfig::default(),
            notifications: PostgresNotificationsConfig::default(),
        }
    }
}

impl Default for PostgresNotificationsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            url: None,
            connections: None,
        }
    }
}

impl TryFrom<PostgresKeys> for PostgresConfig {
    type Error = SecretReferenceError;

    fn try_from(keys: PostgresKeys) -> Result<Self, Self::Error> {
        Ok(Self {
            url: SecretKeys::new(keys.url, keys.url_env, keys.url_file).required("url")?,
            schema: keys.schema,
            pool_size: keys.pool_size,
            command_timeout: keys.command_timeout,
            tls: keys.tls,
            notifications: keys.notifications,
        })
    }
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct PostgresNotificationsKeys {
    enabled: bool,
    url: Option<IgnoredAny>,
    url_env: Option<String>,
    url_file: Option<PathBuf>,
    connections: Option<u32>,
}

impl Default for PostgresNotificationsKeys {
    fn default() -> Self {
        Self {
            enabled: true,
            url: None,
            url_env: None,
            url_file: None,
            connections: None,
        }
    }
}

impl TryFrom<PostgresNotificationsKeys> for PostgresNotificationsConfig {
    type Error = SecretReferenceError;

    fn try_from(keys: PostgresNotificationsKeys) -> Result<Self, Self::Error> {
        Ok(Self {
            enabled: keys.enabled,
            url: SecretKeys::new(keys.url, keys.url_env, keys.url_file).optional("url")?,
            connections: keys.connections,
        })
    }
}

impl<'de> Deserialize<'de> for PostgresConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_checked::<D, PostgresKeys, Self>(deserializer)
    }
}

impl<'de> Deserialize<'de> for PostgresNotificationsConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_checked::<D, PostgresNotificationsKeys, Self>(deserializer)
    }
}

impl Serialize for PostgresConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self {
            url,
            schema,
            pool_size,
            command_timeout,
            tls,
            notifications,
        } = self;
        let mut map = serializer.serialize_map(None)?;
        serialize_secret(&mut map, "url", url)?;
        map.serialize_entry("schema", schema)?;
        map.serialize_entry("pool_size", pool_size)?;
        map.serialize_entry("command_timeout", command_timeout)?;
        map.serialize_entry("tls", tls)?;
        map.serialize_entry("notifications", notifications)?;
        map.end()
    }
}

impl Serialize for PostgresNotificationsConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self {
            enabled,
            url,
            connections,
        } = self;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("enabled", enabled)?;
        serialize_optional_secret(&mut map, "url", url.as_ref())?;
        if *enabled || connections.is_some() {
            map.serialize_entry("connections", &self.connections())?;
        }
        map.end()
    }
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RedisKeys {
    url: Option<IgnoredAny>,
    url_env: Option<String>,
    url_file: Option<PathBuf>,
    shards: Option<Vec<ShardKeys>>,
    mode: RedisMode,
    sentinel: Option<SentinelConfig>,
    tls: BackendTlsConfig,
    key_prefix: KeyPrefix,
    pool_size: u32,
    pubsub_connections: u32,
    command_timeout: ConfigDuration,
}

impl Default for RedisKeys {
    fn default() -> Self {
        Self {
            url: None,
            url_env: None,
            url_file: None,
            shards: None,
            mode: RedisMode::default(),
            sentinel: None,
            tls: BackendTlsConfig::default(),
            key_prefix: KeyPrefix::default(),
            pool_size: 16,
            pubsub_connections: 1,
            command_timeout: ConfigDuration::from_secs(2),
        }
    }
}

impl TryFrom<RedisKeys> for RedisConfig {
    type Error = SecretReferenceError;

    fn try_from(keys: RedisKeys) -> Result<Self, Self::Error> {
        let url = SecretKeys::new(keys.url, keys.url_env, keys.url_file);
        let endpoints = match keys.shards {
            None => vec![RedisEndpoint::new(url.required("url")?)],
            Some(shards) => {
                if url.is_set() {
                    return Err(SecretReferenceError::ShardsBesideUrl);
                }
                shards
                    .into_iter()
                    .map(RedisEndpoint::try_from)
                    .collect::<Result<_, _>>()?
            }
        };
        Ok(Self {
            endpoints,
            mode: keys.mode,
            sentinel: keys.sentinel,
            tls: keys.tls,
            key_prefix: keys.key_prefix,
            pool_size: keys.pool_size,
            pubsub_connections: keys.pubsub_connections,
            command_timeout: keys.command_timeout,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShardKeys {
    url: Option<IgnoredAny>,
    url_env: Option<String>,
    url_file: Option<PathBuf>,
    mode: Option<RedisMode>,
    sentinel: Option<SentinelConfig>,
    tls: Option<BackendTlsConfig>,
    pool_size: Option<u32>,
    key_prefix: Option<IgnoredAny>,
    pubsub_connections: Option<IgnoredAny>,
    command_timeout: Option<IgnoredAny>,
}

impl TryFrom<ShardKeys> for RedisEndpoint {
    type Error = SecretReferenceError;

    fn try_from(keys: ShardKeys) -> Result<Self, Self::Error> {
        let shared = [
            ("key_prefix", keys.key_prefix.is_some()),
            ("pubsub_connections", keys.pubsub_connections.is_some()),
            ("command_timeout", keys.command_timeout.is_some()),
        ];
        if let Some((key, _)) = shared.into_iter().find(|(_, set)| *set) {
            return Err(SecretReferenceError::SharedOption { key });
        }
        Ok(Self {
            url: SecretKeys::new(keys.url, keys.url_env, keys.url_file).required("url")?,
            mode: keys.mode,
            sentinel: keys.sentinel,
            tls: keys.tls,
            pool_size: keys.pool_size,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SentinelKeys {
    master_name: String,
    nodes: Vec<HostPort>,
    #[serde(default)]
    password: Option<IgnoredAny>,
    #[serde(default)]
    password_env: Option<String>,
    #[serde(default)]
    password_file: Option<PathBuf>,
}

impl TryFrom<SentinelKeys> for SentinelConfig {
    type Error = SecretReferenceError;

    fn try_from(keys: SentinelKeys) -> Result<Self, Self::Error> {
        Ok(Self {
            master_name: keys.master_name,
            nodes: keys.nodes,
            password: SecretKeys::new(keys.password, keys.password_env, keys.password_file)
                .optional("password")?,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BackendClientCertKeys {
    cert_file: PathBuf,
    #[serde(default)]
    key: Option<IgnoredAny>,
    #[serde(default)]
    key_env: Option<String>,
    #[serde(default)]
    key_file: Option<PathBuf>,
}

impl TryFrom<BackendClientCertKeys> for BackendClientCertConfig {
    type Error = SecretReferenceError;

    fn try_from(keys: BackendClientCertKeys) -> Result<Self, Self::Error> {
        Ok(Self {
            cert_file: keys.cert_file,
            key: SecretKeys::new(keys.key, keys.key_env, keys.key_file).required("key")?,
        })
    }
}

impl<'de> Deserialize<'de> for BackendClientCertConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_checked::<D, BackendClientCertKeys, Self>(deserializer)
    }
}

impl<'de> Deserialize<'de> for RedisConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_checked::<D, RedisKeys, Self>(deserializer)
    }
}

impl<'de> Deserialize<'de> for SentinelConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_checked::<D, SentinelKeys, Self>(deserializer)
    }
}

impl Serialize for RedisConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self {
            endpoints,
            mode,
            sentinel,
            tls,
            key_prefix,
            pool_size,
            pubsub_connections,
            command_timeout,
        } = self;
        let mut map = serializer.serialize_map(None)?;
        match endpoints.as_slice() {
            [endpoint] if !endpoint.sets_options() => {
                serialize_secret(&mut map, "url", &endpoint.url)?;
            }
            shards => map.serialize_entry("shards", &ShardList(shards))?,
        }
        map.serialize_entry("mode", mode)?;
        map.serialize_entry("sentinel", sentinel)?;
        map.serialize_entry("tls", tls)?;
        map.serialize_entry("key_prefix", key_prefix)?;
        map.serialize_entry("pool_size", pool_size)?;
        map.serialize_entry("pubsub_connections", pubsub_connections)?;
        map.serialize_entry("command_timeout", command_timeout)?;
        map.end()
    }
}

struct ShardList<'a>(&'a [RedisEndpoint]);

impl Serialize for ShardList<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(Shard))
    }
}

struct Shard<'a>(&'a RedisEndpoint);

impl Serialize for Shard<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let RedisEndpoint {
            url,
            mode,
            sentinel,
            tls,
            pool_size,
        } = self.0;
        let mut map = serializer.serialize_map(None)?;
        serialize_secret(&mut map, "url", url)?;
        if let Some(mode) = mode {
            map.serialize_entry("mode", mode)?;
        }
        if let Some(sentinel) = sentinel {
            map.serialize_entry("sentinel", sentinel)?;
        }
        if let Some(tls) = tls {
            map.serialize_entry("tls", tls)?;
        }
        if let Some(pool_size) = pool_size {
            map.serialize_entry("pool_size", pool_size)?;
        }
        map.end()
    }
}

impl Serialize for SentinelConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self {
            master_name,
            nodes,
            password,
        } = self;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("master_name", master_name)?;
        map.serialize_entry("nodes", nodes)?;
        serialize_optional_secret(&mut map, "password", password.as_ref())?;
        map.end()
    }
}

impl Serialize for BackendClientCertConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self { cert_file, key } = self;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("cert_file", cert_file)?;
        serialize_secret(&mut map, "key", key)?;
        map.end()
    }
}

#[cfg(test)]
#[path = "backend_test.rs"]
mod backend_test;
