use std::path::PathBuf;

use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer};

use crate::secret::{SecretKeys, deserialize_checked};
use crate::{ConfigDuration, HostPort, KeyPrefix, SecretRef, SecretReferenceError};

/// `backend`: which Backend adapter holds the cluster's shared state.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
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
    pub tls: RedisTlsConfig,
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

/// `backend.redis.tls`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RedisTlsConfig {
    pub enabled: bool,
    pub ca_file: Option<PathBuf>,
    pub client_cert: Option<RedisClientCertConfig>,
    pub insecure_skip_verify: bool,
}

/// `backend.redis.tls.client_cert`: the certificate chain a node presents to Redis, and its private key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedisClientCertConfig {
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
    tls: RedisTlsConfig,
    key_prefix: KeyPrefix,
    pool_size: u32,
    pubsub_connections: u32,
    command_timeout: ConfigDuration,
}

impl Default for RedisKeys {
    #[expect(
        clippy::expect_used,
        reason = "the default Redis key prefix is not empty"
    )]
    fn default() -> Self {
        Self {
            url: None,
            url_env: None,
            url_file: None,
            mode: RedisMode::default(),
            sentinel: None,
            tls: RedisTlsConfig::default(),
            key_prefix: KeyPrefix::new("ostrel:")
                .expect("the default Redis key prefix is not empty"),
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
struct RedisClientCertKeys {
    cert_file: PathBuf,
    #[serde(default)]
    key: Option<IgnoredAny>,
    #[serde(default)]
    key_env: Option<String>,
    #[serde(default)]
    key_file: Option<PathBuf>,
}

impl TryFrom<RedisClientCertKeys> for RedisClientCertConfig {
    type Error = SecretReferenceError;

    fn try_from(keys: RedisClientCertKeys) -> Result<Self, Self::Error> {
        Ok(Self {
            cert_file: keys.cert_file,
            key: SecretKeys::new(keys.key, keys.key_env, keys.key_file).required("key")?,
        })
    }
}

impl<'de> Deserialize<'de> for RedisClientCertConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_checked::<D, RedisClientCertKeys, Self>(deserializer)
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

#[cfg(test)]
#[path = "backend_test.rs"]
mod backend_test;
