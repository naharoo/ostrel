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
}

config_enum! {
    pub enum BackendKind {
        Memory = "memory",
        Redis = "redis",
    }
}

/// `backend.redis`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedisConfig {
    pub url: SecretRef,
    pub mode: RedisMode,
    pub sentinel: Option<SentinelConfig>,
    pub tls: BackendTlsConfig,
    pub key_prefix: KeyPrefix,
    pub pool_size: u32,
    pub pubsub_connections: u32,
    pub command_timeout: ConfigDuration,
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
struct RedisKeys {
    url: Option<IgnoredAny>,
    url_env: Option<String>,
    url_file: Option<PathBuf>,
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
        Ok(Self {
            url: SecretKeys::new(keys.url, keys.url_env, keys.url_file).required("url")?,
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
            url,
            mode,
            sentinel,
            tls,
            key_prefix,
            pool_size,
            pubsub_connections,
            command_timeout,
        } = self;
        let mut map = serializer.serialize_map(None)?;
        serialize_secret(&mut map, "url", url)?;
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
