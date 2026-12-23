use std::path::PathBuf;

use crate::test_support::{parse_section, valid_config, violation, violations};
use crate::{
    BackendClientCertConfig, BackendKind, ClusterConfig, Condition, ConfigDuration, RedisConfig,
    RedisMode, SecretRef, ViolationKind,
};

fn redis(yaml: &str) -> RedisConfig {
    parse_section(yaml)
}

fn redis_backend(redis: RedisConfig) -> ClusterConfig {
    let mut config = valid_config();
    config.backend.kind = BackendKind::Redis;
    config.backend.redis = Some(redis);
    config
}

fn standalone() -> RedisConfig {
    redis("url_env: OSTREL_REDIS_URL")
}

#[test]
fn accepts_standalone_and_sentinel_redis() {
    assert_eq!(violations(&redis_backend(standalone())), []);
    let sentinel = redis(
        "{ url_env: OSTREL_REDIS_URL, mode: sentinel, \
           sentinel: { master_name: ostrel, nodes: [\"s-0:26379\"] }, \
           tls: { enabled: true, ca_file: /etc/ca.pem, insecure_skip_verify: true } }",
    );
    assert_eq!(violations(&redis_backend(sentinel)), []);
}

#[test]
fn redis_backend_requires_redis_section() {
    let mut config = valid_config();
    config.backend.kind = BackendKind::Redis;
    assert_eq!(
        violations(&config),
        violation(
            "backend.redis",
            ViolationKind::Required {
                when: Condition::BackendKindIs(BackendKind::Redis)
            }
        )
    );
}

#[test]
fn memory_backend_rejects_redis_section() {
    let mut config = valid_config();
    config.backend.redis = Some(standalone());
    assert_eq!(
        violations(&config),
        violation(
            "backend.redis",
            ViolationKind::NotAllowed {
                when: Condition::BackendKindIs(BackendKind::Memory)
            }
        )
    );
}

#[test]
fn sentinel_mode_requires_sentinel_section() {
    let mut sentinel = standalone();
    sentinel.mode = RedisMode::Sentinel;
    assert_eq!(
        violations(&redis_backend(sentinel)),
        violation(
            "backend.redis.sentinel",
            ViolationKind::Required {
                when: Condition::RedisModeIs(RedisMode::Sentinel)
            }
        )
    );
}

#[test]
fn standalone_mode_rejects_sentinel_section() {
    let config = redis_backend(redis(
        "{ url_env: OSTREL_REDIS_URL, sentinel: { master_name: ostrel, nodes: [\"s-0:26379\"] } }",
    ));
    assert_eq!(
        violations(&config),
        violation(
            "backend.redis.sentinel",
            ViolationKind::NotAllowed {
                when: Condition::RedisModeIs(RedisMode::Standalone)
            }
        )
    );
}

#[test]
fn sentinel_needs_master_name_and_nodes() {
    let config = redis_backend(redis(
        "{ url_env: OSTREL_REDIS_URL, mode: sentinel, sentinel: { master_name: \"\", nodes: [] } }",
    ));
    assert_eq!(
        violations(&config),
        [
            ("backend.redis.sentinel.master_name", ViolationKind::Empty),
            ("backend.redis.sentinel.nodes", ViolationKind::Empty),
        ]
        .map(|(key, kind)| (key.to_owned(), kind))
    );
}

#[test]
fn rejects_zero_pool_sizes_and_command_timeout() {
    let mut zeroed = standalone();
    zeroed.pool_size = 0;
    zeroed.pubsub_connections = 0;
    zeroed.command_timeout = ConfigDuration::ZERO;
    assert_eq!(
        violations(&redis_backend(zeroed)),
        [
            ("backend.redis.pool_size", ViolationKind::NotPositive),
            (
                "backend.redis.pubsub_connections",
                ViolationKind::NotPositive
            ),
            ("backend.redis.command_timeout", ViolationKind::NotPositive),
        ]
        .map(|(key, kind)| (key.to_owned(), kind))
    );
}

#[test]
fn tls_settings_require_tls_enabled() {
    let mut plain = standalone();
    plain.tls.ca_file = Some(PathBuf::from("/etc/ca.pem"));
    plain.tls.client_cert = Some(BackendClientCertConfig {
        cert_file: PathBuf::from("/etc/client.pem"),
        key: SecretRef::File(PathBuf::from("/run/secrets/client.key")),
    });
    plain.tls.insecure_skip_verify = true;
    assert_eq!(
        violations(&redis_backend(plain)),
        [
            (
                "backend.redis.tls.ca_file",
                ViolationKind::NotAllowed {
                    when: Condition::RedisTlsDisabled
                }
            ),
            (
                "backend.redis.tls.client_cert",
                ViolationKind::NotAllowed {
                    when: Condition::RedisTlsDisabled
                }
            ),
            (
                "backend.redis.tls.insecure_skip_verify",
                ViolationKind::NotAllowed {
                    when: Condition::RedisTlsDisabled
                }
            ),
        ]
        .map(|(key, kind)| (key.to_owned(), kind))
    );
}
