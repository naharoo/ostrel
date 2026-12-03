use std::fmt;
use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_config::{
    HostPort, RedisConfig, RedisMode, SecretResolutionError, SecretSource, SentinelConfig,
};
use redis::sentinel::{SentinelClient, SentinelClientBuilder, SentinelServerType};
use redis::{
    ConnectionAddr, ConnectionInfo, IntoConnectionInfo, ProtocolVersion, RedisConnectionInfo,
    RedisError, RedisResult,
};

use crate::keys::{KeyPrefix, KeyPrefixError};

/// How the adapter reaches Redis and names its keys, with every secret resolved.
#[derive(Debug)]
pub struct RedisSettings {
    pub(crate) target: RedisTarget,
    pub(crate) key_prefix: KeyPrefix,
    pub(crate) pool_size: NonZeroU32,
    pub(crate) command_timeout: Duration,
}

/// The Redis primary commands go to: one server, or the primary that Sentinel names.
pub enum RedisTarget {
    Standalone(ConnectionInfo),
    /// The URL's host is not used: the sentinels name the primary. Its credentials and database apply to it.
    Sentinel {
        master_name: String,
        client: SentinelClient,
    },
}

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum SettingsError {
    #[error("cannot read backend.redis.url")]
    Url(#[source] SecretResolutionError),
    #[error("backend.redis.url is not a Redis URL")]
    InvalidUrl {
        #[source]
        source: RedisError,
    },
    #[error("TLS connections to Redis are not supported yet")]
    TlsNotSupported,
    #[error(transparent)]
    KeyPrefix(#[from] KeyPrefixError),
    #[error("backend.redis.pool_size must be at least 1")]
    ZeroPoolSize,
    #[error("backend.redis.command_timeout must be positive")]
    ZeroCommandTimeout,
    #[error("backend.redis.mode sentinel needs backend.redis.sentinel")]
    SentinelSectionMissing,
    #[error("backend.redis.sentinel is set but backend.redis.mode is standalone")]
    SentinelSectionUnused,
    #[error("cannot read backend.redis.sentinel.password")]
    SentinelPassword(#[source] SecretResolutionError),
    #[error("invalid Sentinel settings")]
    Sentinel {
        #[source]
        source: RedisError,
    },
}

impl RedisSettings {
    pub fn new(
        target: RedisTarget,
        key_prefix: KeyPrefix,
        pool_size: NonZeroU32,
        command_timeout: Duration,
    ) -> Result<Self, SettingsError> {
        if command_timeout.is_zero() {
            return Err(SettingsError::ZeroCommandTimeout);
        }
        Ok(Self {
            target,
            key_prefix,
            pool_size,
            command_timeout,
        })
    }

    /// Settings from the `backend.redis` config section, reading its secrets from `secrets`.
    pub fn from_config(
        config: &RedisConfig,
        secrets: &impl SecretSource,
    ) -> Result<Self, SettingsError> {
        if config.tls.enabled {
            return Err(SettingsError::TlsNotSupported);
        }
        let url = config.url.resolve(secrets).map_err(SettingsError::Url)?;
        let url = String::from_utf8_lossy(url.expose());
        let target = match (config.mode, &config.sentinel) {
            (RedisMode::Standalone, None) => RedisTarget::standalone(&url)?,
            (RedisMode::Sentinel, Some(sentinel)) => sentinel_target(sentinel, &url, secrets)?,
            (RedisMode::Sentinel, None) => return Err(SettingsError::SentinelSectionMissing),
            (RedisMode::Standalone, Some(_)) => return Err(SettingsError::SentinelSectionUnused),
        };
        Self::new(
            target,
            KeyPrefix::new(config.key_prefix.clone())?,
            NonZeroU32::new(config.pool_size).ok_or(SettingsError::ZeroPoolSize)?,
            config.command_timeout.into(),
        )
    }
}

impl RedisTarget {
    pub fn standalone(url: &str) -> Result<Self, SettingsError> {
        Ok(Self::Standalone(parse_url(url)?))
    }

    pub fn sentinel(
        master_name: &str,
        sentinels: &[HostPort],
        sentinel_password: Option<&str>,
        primary_url: &str,
    ) -> Result<Self, SettingsError> {
        let primary = parse_url(primary_url)?;
        let client = sentinel_client(
            master_name,
            sentinels,
            sentinel_password,
            primary.redis_settings(),
        )
        .map_err(|source| SettingsError::Sentinel { source })?;
        Ok(Self::Sentinel {
            master_name: master_name.to_owned(),
            client,
        })
    }
}

fn sentinel_client(
    master_name: &str,
    sentinels: &[HostPort],
    sentinel_password: Option<&str>,
    primary: &RedisConnectionInfo,
) -> RedisResult<SentinelClient> {
    let sentinels = sentinels
        .iter()
        .map(|sentinel| ConnectionAddr::Tcp(sentinel.host().to_owned(), sentinel.port()));
    let mut builder =
        SentinelClientBuilder::new(sentinels, master_name, SentinelServerType::Master)?
            .set_client_to_redis_db(primary.db())
            .set_client_to_redis_protocol(primary.protocol());
    if let Some(username) = primary.username() {
        builder = builder.set_client_to_redis_username(username);
    }
    if let Some(password) = primary.password() {
        builder = builder.set_client_to_redis_password(password);
    }
    if let Some(password) = sentinel_password {
        builder = builder.set_client_to_sentinel_password(password);
    }
    builder.build()
}

fn sentinel_target(
    sentinel: &SentinelConfig,
    primary_url: &str,
    secrets: &impl SecretSource,
) -> Result<RedisTarget, SettingsError> {
    let password = sentinel
        .password
        .as_ref()
        .map(|password| password.resolve(secrets))
        .transpose()
        .map_err(SettingsError::SentinelPassword)?;
    let password = password.map(|password| String::from_utf8_lossy(password.expose()).into_owned());
    RedisTarget::sentinel(
        &sentinel.master_name,
        &sentinel.nodes,
        password.as_deref(),
        primary_url,
    )
}

/// Commands go over RESP3, which every supported server speaks.
fn parse_url(url: &str) -> Result<ConnectionInfo, SettingsError> {
    if redis::parse_redis_url(url).is_some_and(|url| matches!(url.scheme(), "rediss" | "valkeys")) {
        return Err(SettingsError::TlsNotSupported);
    }
    let info = url
        .into_connection_info()
        .map_err(|source| SettingsError::InvalidUrl { source })?;
    let redis_settings = info
        .redis_settings()
        .clone()
        .set_protocol(ProtocolVersion::RESP3);
    Ok(info.set_redis_settings(redis_settings))
}

impl fmt::Debug for RedisTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Standalone(info) => f.debug_tuple("Standalone").field(info).finish(),
            Self::Sentinel { master_name, .. } => f
                .debug_struct("Sentinel")
                .field("master_name", master_name)
                .finish_non_exhaustive(),
        }
    }
}

#[cfg(test)]
#[path = "settings_test.rs"]
mod settings_test;
