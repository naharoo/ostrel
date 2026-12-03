use std::path::PathBuf;

use ostrel_config::{
    ConfigDuration, RedisClientCertConfig, RedisMode, RedisTlsConfig, SecretRef, SentinelConfig,
};
use redis::{ConnectionAddr, ErrorKind, ProtocolVersion};

use super::*;
use crate::test_support::{FakeSecrets, TestPki};
use crate::tls::{ServerCheck, Transport};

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

fn redis_url(url: &str) -> FakeSecrets {
    FakeSecrets::default()
        .with_env("REDIS_URL", url)
        .with_env("SENTINEL_PASSWORD", "sentinel-secret")
}

fn tls_enabled(config: RedisConfig) -> RedisConfig {
    RedisConfig {
        tls: RedisTlsConfig {
            enabled: true,
            ..RedisTlsConfig::default()
        },
        ..config
    }
}

fn tls_skipping_the_server_check(config: RedisConfig) -> RedisConfig {
    RedisConfig {
        tls: RedisTlsConfig {
            enabled: true,
            insecure_skip_verify: true,
            ..RedisTlsConfig::default()
        },
        ..config
    }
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
    let error = from_config(&standalone_config(), &FakeSecrets::default()).unwrap_err();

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
fn the_config_sets_the_number_of_pub_sub_connections() {
    let config = RedisConfig {
        pubsub_connections: 3,
        ..standalone_config()
    };

    let settings = from_config(&config, &redis_url("redis://redis-0")).unwrap();

    assert_eq!(settings.pubsub_connections, NonZeroU32::new(3).unwrap());
}

#[test]
fn settings_made_in_code_have_one_pub_sub_connection_unless_told_otherwise() {
    let settings = RedisSettings::new(
        RedisTarget::standalone("redis://redis-0").unwrap(),
        KeyPrefix::new("ostrel:").unwrap(),
        NonZeroU32::new(1).unwrap(),
        Duration::from_secs(1),
    )
    .unwrap();
    assert_eq!(settings.pubsub_connections, NonZeroU32::new(1).unwrap());

    let settings = settings.with_pubsub_connections(NonZeroU32::new(2).unwrap());

    assert_eq!(settings.pubsub_connections, NonZeroU32::new(2).unwrap());
}

#[test]
fn a_zero_command_timeout_in_the_config_is_rejected() {
    let config = RedisConfig {
        command_timeout: ConfigDuration::from_millis(0),
        ..standalone_config()
    };

    let error = from_config(&config, &redis_url("redis://redis-0")).unwrap_err();

    assert_eq!(error, SettingsError::ZeroCommandTimeout);
}

#[test]
fn no_pub_sub_connection_is_rejected() {
    let config = RedisConfig {
        pubsub_connections: 0,
        ..standalone_config()
    };

    let error = from_config(&config, &redis_url("redis://redis-0")).unwrap_err();

    assert_eq!(error, SettingsError::ZeroPubsubConnections);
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
        &FakeSecrets::default().with_env("REDIS_URL", "redis://redis-0"),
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
    let error =
        RedisTarget::sentinel("ostrel-master", &[], None, "redis://redis-0", None).unwrap_err();

    let SettingsError::Sentinel { source } = &error else {
        panic!("expected a sentinel error, got {error:?}");
    };
    assert_eq!(source.kind(), ErrorKind::EmptySentinelList);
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
        SettingsError::InsecureUrlFragment.to_string(),
        "backend.redis.url must not turn off certificate checks with #insecure; set backend.redis.tls.insecure_skip_verify instead"
    );
    assert_eq!(
        SettingsError::TlsOverUnixSocket.to_string(),
        "TLS cannot secure the Unix socket that backend.redis.url names"
    );
    assert_eq!(
        SettingsError::ZeroPoolSize.to_string(),
        "backend.redis.pool_size must be at least 1"
    );
    assert_eq!(
        SettingsError::ZeroPubsubConnections.to_string(),
        "backend.redis.pubsub_connections must be at least 1"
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

#[test]
fn a_redis_url_without_tls_connects_in_plain_text() {
    let settings = from_config(&standalone_config(), &redis_url("redis://redis-0:6380")).unwrap();

    assert_eq!(
        standalone_info(&settings).addr(),
        &ConnectionAddr::Tcp("redis-0".to_owned(), 6380)
    );
    assert_eq!(settings.transport(), Transport::Plaintext);
}

#[test]
fn a_rediss_url_connects_over_tls_verified_by_the_system_roots() {
    for url in ["rediss://redis-0:6380", "valkeys://redis-0:6380"] {
        let settings = from_config(&standalone_config(), &redis_url(url)).unwrap();

        assert_eq!(
            standalone_info(&settings).addr(),
            &ConnectionAddr::TcpTls {
                host: "redis-0".to_owned(),
                port: 6380,
                insecure: false,
                tls_params: None,
            },
            "{url}"
        );
        assert_eq!(settings.transport(), Transport::Tls(ServerCheck::Verify));
    }
}

#[test]
fn enabled_tls_secures_a_redis_url() {
    let settings = from_config(
        &tls_enabled(standalone_config()),
        &redis_url("redis://ostrel:s3cret@redis-0:6380/2"),
    )
    .unwrap();

    let info = standalone_info(&settings);
    assert_eq!(
        info.addr(),
        &ConnectionAddr::TcpTls {
            host: "redis-0".to_owned(),
            port: 6380,
            insecure: false,
            tls_params: None,
        }
    );
    assert_eq!(info.redis_settings().db(), 2);
    assert_eq!(info.redis_settings().username(), Some("ostrel"));
    assert_eq!(info.redis_settings().protocol(), ProtocolVersion::RESP3);
    assert_eq!(settings.transport(), Transport::Tls(ServerCheck::Verify));
}

#[test]
fn insecure_skip_verify_connects_without_checking_the_server() {
    let settings = from_config(
        &tls_skipping_the_server_check(standalone_config()),
        &redis_url("rediss://redis-0:6380"),
    )
    .unwrap();

    assert_eq!(
        standalone_info(&settings).addr(),
        &ConnectionAddr::TcpTls {
            host: "redis-0".to_owned(),
            port: 6380,
            insecure: true,
            tls_params: None,
        }
    );
    assert_eq!(settings.transport(), Transport::Tls(ServerCheck::Skip));
}

#[test]
fn an_insecure_url_fragment_is_rejected() {
    for config in [standalone_config(), sentinel_config()] {
        let error = from_config(&config, &redis_url("rediss://redis-0#insecure")).unwrap_err();

        assert_eq!(error, SettingsError::InsecureUrlFragment);
    }
}

#[test]
fn tls_cannot_secure_a_unix_socket() {
    let error = from_config(
        &tls_enabled(standalone_config()),
        &redis_url("redis+unix:///run/redis.sock"),
    )
    .unwrap_err();

    assert_eq!(error, SettingsError::TlsOverUnixSocket);
}

#[test]
fn a_unix_socket_without_tls_connects_in_plain_text() {
    let settings = from_config(
        &standalone_config(),
        &redis_url("redis+unix:///run/redis.sock"),
    )
    .unwrap();

    assert_eq!(
        standalone_info(&settings).addr(),
        &ConnectionAddr::Unix(PathBuf::from("/run/redis.sock"))
    );
    assert_eq!(settings.transport(), Transport::Plaintext);
}

#[test]
fn tls_settings_are_checked_when_the_settings_are_read() {
    let config = RedisConfig {
        tls: RedisTlsConfig {
            enabled: true,
            ca_file: Some(PathBuf::from("/etc/ostrel/redis-ca.pem")),
            ..RedisTlsConfig::default()
        },
        ..standalone_config()
    };

    let error = from_config(&config, &redis_url("rediss://redis-0")).unwrap_err();

    assert_eq!(
        error,
        SettingsError::CaFile(SecretResolutionError::FileUnreadable {
            path: PathBuf::from("/etc/ostrel/redis-ca.pem"),
            source: std::io::Error::from(std::io::ErrorKind::NotFound),
        })
    );
}

#[test]
fn a_sentinel_target_without_tls_reaches_sentinels_and_primary_in_plain_text() {
    let settings = from_config(&sentinel_config(), &redis_url("redis://redis-0")).unwrap();

    assert_eq!(settings.transport(), Transport::Plaintext);
}

#[test]
fn a_sentinel_target_with_tls_reaches_sentinels_and_primary_over_tls() {
    let secured = from_config(
        &tls_enabled(sentinel_config()),
        &redis_url("redis://redis-0"),
    )
    .unwrap();
    let by_url = from_config(&sentinel_config(), &redis_url("rediss://redis-0")).unwrap();
    let unverified = from_config(
        &tls_skipping_the_server_check(sentinel_config()),
        &redis_url("rediss://redis-0"),
    )
    .unwrap();

    assert_eq!(secured.transport(), Transport::Tls(ServerCheck::Verify));
    assert_eq!(by_url.transport(), Transport::Tls(ServerCheck::Verify));
    assert_eq!(unverified.transport(), Transport::Tls(ServerCheck::Skip));
}

#[test]
fn tls_secrets_are_read_once_and_never_shown() {
    let pki = TestPki::new();
    let client = pki.issue(&["ostrel-node"]);
    let secrets = redis_url("rediss://ostrel:s3cret@redis-0")
        .with_file("/etc/ostrel/redis-ca.pem", pki.ca_pem())
        .with_file("/etc/ostrel/redis-client.pem", client.cert_pem)
        .with_file("/run/secrets/redis-client.key", client.key_pem.clone());
    let tls = RedisTlsConfig {
        enabled: true,
        ca_file: Some(PathBuf::from("/etc/ostrel/redis-ca.pem")),
        client_cert: Some(RedisClientCertConfig {
            cert_file: PathBuf::from("/etc/ostrel/redis-client.pem"),
            key: SecretRef::File(PathBuf::from("/run/secrets/redis-client.key")),
        }),
        insecure_skip_verify: false,
    };
    let standalone = RedisConfig {
        tls: tls.clone(),
        ..standalone_config()
    };
    let sentinel = RedisConfig {
        tls,
        ..sentinel_config()
    };

    let shown = [
        format!("{:?}", from_config(&standalone, &secrets).unwrap()),
        format!("{:?}", from_config(&sentinel, &secrets).unwrap()),
    ];

    assert_eq!(secrets.reads_of("/run/secrets/redis-client.key"), 2);
    for shown in shown {
        assert!(!shown.contains("s3cret"), "{shown}");
        for line in client
            .key_pem
            .lines()
            .filter(|line| !line.starts_with("-----"))
        {
            assert!(!shown.contains(line), "{shown}");
        }
    }
}
