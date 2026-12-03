use std::path::PathBuf;

use super::*;
use crate::test_support::{parse_section, section_error};
use crate::{ConfigDuration, SecretRef};

#[test]
fn memory_backend_has_no_redis_section() {
    let backend: BackendConfig = parse_section("kind: memory\n");
    assert_eq!(
        backend,
        BackendConfig {
            kind: BackendKind::Memory,
            redis: None
        }
    );
}

#[test]
fn unknown_backend_kind_is_rejected() {
    let error = section_error::<BackendConfig>("kind: postgres\n");
    assert_eq!(
        error.message(),
        "invalid value: string \"postgres\", expected one of `memory`, `redis`"
    );
}

#[test]
fn redis_defaults_match_the_spec() {
    let redis: RedisConfig = parse_section("url_env: OSTREL_REDIS_URL\n");
    assert_eq!(
        redis,
        RedisConfig {
            url: SecretRef::Env("OSTREL_REDIS_URL".to_owned()),
            mode: RedisMode::Standalone,
            sentinel: None,
            tls: RedisTlsConfig {
                enabled: false,
                ca_file: None,
                insecure_skip_verify: false
            },
            key_prefix: "ostrel:".to_owned(),
            pool_size: 16,
            pubsub_connections: 1,
            command_timeout: ConfigDuration::from_secs(2),
        }
    );
}

#[test]
fn redis_url_from_file_is_accepted() {
    let redis: RedisConfig = parse_section("url_file: /run/secrets/redis-url\n");
    assert_eq!(
        redis.url,
        SecretRef::File(PathBuf::from("/run/secrets/redis-url"))
    );
}

#[test]
fn redis_url_reference_is_required() {
    let error = section_error::<RedisConfig>("mode: standalone\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: one of `url_env` or `url_file` is required"
    );
}

#[test]
fn redis_url_with_both_env_and_file_is_rejected() {
    let error = crate::ClusterConfig::from_yaml(
        "cluster: { name: t }\nlisteners: []\nbackend:\n  kind: redis\n  redis:\n    url_env: U\n    url_file: /u\n",
    )
    .unwrap_err();
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: set exactly one of `url_env` and `url_file`, not both"
    );
    assert_eq!(
        error.location(),
        Some(crate::Location { line: 5, column: 3 })
    );
}

#[test]
fn inline_redis_url_is_rejected() {
    let error = section_error::<RedisConfig>("url: redis://user:pass@host:6379/0\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: `url` must not hold a secret inline; reference it with `url_env` or `url_file`"
    );
    assert_eq!(
        error.to_string(),
        "invalid value: map, expected a valid secret reference: `url` must not hold a secret inline; reference it with `url_env` or `url_file`"
    );
}

#[test]
fn sentinel_mode_with_password_reference() {
    let redis: RedisConfig = parse_section(
        "url_env: U\nmode: sentinel\nsentinel: { master_name: ostrel, nodes: [\"s-0:26379\", \"s-1:26379\"], password_env: SP }\n",
    );
    assert_eq!(redis.mode, RedisMode::Sentinel);
    let sentinel = redis.sentinel.unwrap();
    assert_eq!(sentinel.master_name, "ostrel");
    assert_eq!(
        sentinel
            .nodes
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["s-0:26379", "s-1:26379"]
    );
    assert_eq!(sentinel.password, Some(SecretRef::Env("SP".to_owned())));
}

#[test]
fn sentinel_password_is_optional() {
    let sentinel: SentinelConfig = parse_section("master_name: m\nnodes: [\"s:26379\"]\n");
    assert_eq!(sentinel.password, None);
}

#[test]
fn inline_sentinel_password_is_rejected() {
    let error = section_error::<SentinelConfig>(
        "master_name: m\nnodes: [\"s:26379\"]\npassword: hunter2\n",
    );
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: `password` must not hold a secret inline; reference it with `password_env` or `password_file`"
    );
}

#[test]
fn sentinel_requires_master_name_and_nodes() {
    assert_eq!(
        section_error::<SentinelConfig>("nodes: [\"s:1\"]\n").message(),
        "missing field `master_name`"
    );
    assert_eq!(
        section_error::<SentinelConfig>("master_name: m\n").message(),
        "missing field `nodes`"
    );
}

#[test]
fn sentinel_node_without_port_is_rejected() {
    let error = section_error::<SentinelConfig>("master_name: m\nnodes: [sentinel]\n");
    assert_eq!(
        error.message(),
        "`sentinel` has no port; expected host:port"
    );
}

#[test]
fn redis_tls_settings_are_read() {
    let redis: RedisConfig = parse_section(
        "url_env: U\ntls: { enabled: true, ca_file: /etc/ca.pem, insecure_skip_verify: true }\n",
    );
    assert_eq!(
        redis.tls,
        RedisTlsConfig {
            enabled: true,
            ca_file: Some(PathBuf::from("/etc/ca.pem")),
            insecure_skip_verify: true
        }
    );
}

#[test]
fn unknown_redis_mode_is_rejected() {
    let error = section_error::<RedisConfig>("url_env: U\nmode: cluster\n");
    assert_eq!(
        error.message(),
        "invalid value: string \"cluster\", expected one of `standalone`, `sentinel`"
    );
}

#[test]
fn backend_kinds_are_named_as_in_config() {
    crate::test_support::assert_named(BackendKind::ALL, BackendKind::name, &["memory", "redis"]);
}

#[test]
fn redis_modes_are_named_as_in_config() {
    crate::test_support::assert_named(RedisMode::ALL, RedisMode::name, &["standalone", "sentinel"]);
}
