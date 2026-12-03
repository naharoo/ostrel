use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::path::Path;

use ostrel_config::{ConfigDuration, RedisMode, RedisTlsConfig, SecretRef, SentinelConfig};
use redis::{ConnectionAddr, ErrorKind, ProtocolVersion};

use super::*;

/// Environment variables only; no file exists.
struct FakeSecrets(HashMap<&'static str, &'static str>);

impl FakeSecrets {
    fn new(vars: &[(&'static str, &'static str)]) -> Self {
        Self(vars.iter().copied().collect())
    }
}

impl FakeSecrets {
    fn env_var(&self, name: &str) -> Option<OsString> {
        self.0.get(name).map(OsString::from)
    }

    /// Lends a [`SecretSource`] that reads this fake.
    fn as_source<R>(&self, use_source: impl FnOnce(&SecretSource<'_>) -> R) -> R {
        use_source(&SecretSource {
            env_var: &|name| self.env_var(name),
            read_file: &|_: &Path| Err(io::Error::from(io::ErrorKind::NotFound)),
        })
    }
}

fn from_config(
    config: &RedisConfig,
    secrets: &FakeSecrets,
) -> Result<RedisSettings, SettingsError> {
    secrets.as_source(|source| RedisSettings::from_config(config, source))
}

fn standalone_config() -> RedisConfig {
    RedisConfig {
        url: SecretRef::Env("REDIS_URL".to_owned()),
        mode: RedisMode::Standalone,
        sentinel: None,
        tls: RedisTlsConfig::default(),
        key_prefix: "ostrel:".to_owned(),
        pool_size: 16,
        pubsub_connections: 1,
        command_timeout: ConfigDuration::from_secs(2),
    }
}

fn sentinel_config() -> RedisConfig {
    RedisConfig {
        mode: RedisMode::Sentinel,
        sentinel: Some(SentinelConfig {
            master_name: "ostrel-master".to_owned(),
            nodes: vec![
                "sentinel-0:26379".parse().unwrap(),
                "sentinel-1:26379".parse().unwrap(),
            ],
            password: Some(SecretRef::Env("SENTINEL_PASSWORD".to_owned())),
        }),
        ..standalone_config()
    }
}

fn redis_url(url: &'static str) -> FakeSecrets {
    FakeSecrets::new(&[("REDIS_URL", url), ("SENTINEL_PASSWORD", "sentinel-secret")])
}

fn standalone_info(settings: &RedisSettings) -> &ConnectionInfo {
    let RedisTarget::Standalone(info) = &settings.target else {
        panic!("expected a standalone target, got {:?}", settings.target);
    };
    info
}

#[test]
fn a_standalone_config_connects_to_the_url_over_resp3() {
    let settings = from_config(
        &standalone_config(),
        &redis_url("redis://ostrel:s3cret@redis-0:6380/2"),
    )
    .unwrap();

    let info = standalone_info(&settings);
    assert_eq!(
        info.addr(),
        &ConnectionAddr::Tcp("redis-0".to_owned(), 6380)
    );
    assert_eq!(info.redis_settings().db(), 2);
    assert_eq!(info.redis_settings().username(), Some("ostrel"));
    assert_eq!(info.redis_settings().password(), Some("s3cret"));
    assert_eq!(info.redis_settings().protocol(), ProtocolVersion::RESP3);
}

#[test]
fn the_config_sets_key_prefix_pool_size_and_command_timeout() {
    let config = RedisConfig {
        key_prefix: "tenant-a:".to_owned(),
        pool_size: 4,
        command_timeout: ConfigDuration::from_millis(500),
        ..standalone_config()
    };

    let settings = from_config(&config, &redis_url("redis://redis-0")).unwrap();

    assert_eq!(settings.key_prefix, KeyPrefix::new("tenant-a:").unwrap());
    assert_eq!(settings.pool_size, NonZeroU32::new(4).unwrap());
    assert_eq!(settings.command_timeout, Duration::from_millis(500));
}

#[test]
fn an_unresolvable_url_secret_is_reported() {
    let error = from_config(&standalone_config(), &FakeSecrets::new(&[])).unwrap_err();

    assert_eq!(
        error,
        SettingsError::Url(SecretResolutionError::EnvVarNotSet {
            var: "REDIS_URL".to_owned()
        })
    );
}

#[test]
fn a_url_redis_cannot_parse_is_invalid() {
    let error = from_config(&standalone_config(), &redis_url("http://redis-0")).unwrap_err();
    let SettingsError::InvalidUrl { source } = &error else {
        panic!("expected an invalid URL, got {error:?}");
    };
    assert_eq!(
        source.to_string(),
        "Redis URL did not parse - InvalidClientConfig"
    );
}

#[test]
fn a_tls_url_is_not_supported_yet() {
    let error = from_config(&standalone_config(), &redis_url("rediss://redis-0")).unwrap_err();

    assert_eq!(error, SettingsError::TlsNotSupported);
}

#[test]
fn enabling_tls_is_not_supported_yet() {
    let config = RedisConfig {
        tls: RedisTlsConfig {
            enabled: true,
            ..RedisTlsConfig::default()
        },
        ..standalone_config()
    };

    let error = from_config(&config, &redis_url("redis://redis-0")).unwrap_err();

    assert_eq!(error, SettingsError::TlsNotSupported);
}

#[test]
fn an_empty_key_prefix_is_rejected() {
    let config = RedisConfig {
        key_prefix: String::new(),
        ..standalone_config()
    };

    let error = from_config(&config, &redis_url("redis://redis-0")).unwrap_err();

    assert_eq!(error, SettingsError::KeyPrefix(KeyPrefixError::Empty));
}

#[test]
fn a_pool_without_connections_is_rejected() {
    let config = RedisConfig {
        pool_size: 0,
        ..standalone_config()
    };

    let error = from_config(&config, &redis_url("redis://redis-0")).unwrap_err();

    assert_eq!(error, SettingsError::ZeroPoolSize);
}

#[test]
fn a_zero_command_timeout_is_rejected() {
    let error = RedisSettings::new(
        RedisTarget::standalone("redis://redis-0").unwrap(),
        KeyPrefix::new("ostrel:").unwrap(),
        NonZeroU32::new(1).unwrap(),
        Duration::ZERO,
    )
    .unwrap_err();

    assert_eq!(error, SettingsError::ZeroCommandTimeout);
}

#[test]
fn a_sentinel_config_finds_the_primary_through_the_sentinels() {
    let settings = from_config(
        &sentinel_config(),
        &redis_url("redis://ostrel:s3cret@ignored:6379/1"),
    )
    .unwrap();

    let RedisTarget::Sentinel { master_name, .. } = &settings.target else {
        panic!("expected a sentinel target, got {:?}", settings.target);
    };
    assert_eq!(master_name, "ostrel-master");
}

#[test]
fn sentinel_mode_needs_the_sentinel_section() {
    let config = RedisConfig {
        sentinel: None,
        ..sentinel_config()
    };

    let error = from_config(&config, &redis_url("redis://redis-0")).unwrap_err();

    assert_eq!(error, SettingsError::SentinelSectionMissing);
}

#[test]
fn standalone_mode_refuses_a_sentinel_section() {
    let config = RedisConfig {
        mode: RedisMode::Standalone,
        ..sentinel_config()
    };

    let error = from_config(&config, &redis_url("redis://redis-0")).unwrap_err();

    assert_eq!(error, SettingsError::SentinelSectionUnused);
}

#[test]
fn an_unresolvable_sentinel_password_is_reported() {
    let error = from_config(
        &sentinel_config(),
        &FakeSecrets::new(&[("REDIS_URL", "redis://redis-0")]),
    )
    .unwrap_err();

    assert_eq!(
        error,
        SettingsError::SentinelPassword(SecretResolutionError::EnvVarNotSet {
            var: "SENTINEL_PASSWORD".to_owned()
        })
    );
}

#[test]
fn a_sentinel_target_needs_at_least_one_sentinel() {
    let error = RedisTarget::sentinel("ostrel-master", &[], None, "redis://redis-0").unwrap_err();

    let SettingsError::Sentinel { source } = &error else {
        panic!("expected a sentinel error, got {error:?}");
    };
    assert_eq!(source.kind(), ErrorKind::EmptySentinelList);
}

#[test]
fn a_sentinel_target_with_a_tls_url_is_not_supported_yet() {
    let sentinels = ["sentinel-0:26379".parse().unwrap()];

    let error =
        RedisTarget::sentinel("ostrel-master", &sentinels, None, "rediss://redis-0").unwrap_err();

    assert_eq!(error, SettingsError::TlsNotSupported);
}

#[test]
fn settings_never_show_a_password() {
    let standalone = from_config(
        &standalone_config(),
        &redis_url("redis://ostrel:s3cret@redis-0"),
    )
    .unwrap();
    let sentinel = from_config(
        &sentinel_config(),
        &redis_url("redis://ostrel:s3cret@redis-0"),
    )
    .unwrap();

    for shown in [format!("{standalone:?}"), format!("{sentinel:?}")] {
        assert!(!shown.contains("s3cret"), "{shown}");
        assert!(!shown.contains("sentinel-secret"), "{shown}");
    }
}

#[test]
fn settings_failures_say_what_went_wrong() {
    assert_eq!(
        SettingsError::TlsNotSupported.to_string(),
        "TLS connections to Redis are not supported yet"
    );
    assert_eq!(
        SettingsError::ZeroPoolSize.to_string(),
        "backend.redis.pool_size must be at least 1"
    );
    assert_eq!(
        SettingsError::ZeroCommandTimeout.to_string(),
        "backend.redis.command_timeout must be positive"
    );
    assert_eq!(
        SettingsError::SentinelSectionMissing.to_string(),
        "backend.redis.mode sentinel needs backend.redis.sentinel"
    );
    assert_eq!(
        SettingsError::SentinelSectionUnused.to_string(),
        "backend.redis.sentinel is set but backend.redis.mode is standalone"
    );
}
