use std::path::PathBuf;

use super::*;
use crate::test_support::{parse_section, section_error};
use crate::{ConfigDuration, SecretRef};

fn urls(redis: &RedisConfig) -> Vec<SecretRef> {
    redis
        .endpoints
        .iter()
        .map(|endpoint| endpoint.url.clone())
        .collect()
}

#[test]
fn memory_backend_has_no_redis_section() {
    let backend: BackendConfig = parse_section("kind: memory\n");
    assert_eq!(
        backend,
        BackendConfig {
            kind: BackendKind::Memory,
            redis: None,
            postgres: None
        }
    );
}

#[test]
fn unknown_backend_kind_is_rejected() {
    let error = section_error::<BackendConfig>("kind: mysql\n");
    assert_eq!(
        error.message(),
        "invalid value: string \"mysql\", expected one of `memory`, `redis`, `postgres`"
    );
}

#[test]
fn redis_defaults_match_the_spec() {
    let redis: RedisConfig = parse_section("url_env: OSTREL_REDIS_URL\n");
    assert_eq!(
        redis,
        RedisConfig {
            endpoints: vec![RedisEndpoint::new(SecretRef::Env(
                "OSTREL_REDIS_URL".to_owned()
            ))],
            mode: RedisMode::Standalone,
            sentinel: None,
            tls: BackendTlsConfig {
                enabled: false,
                ca_file: None,
                client_cert: None,
                insecure_skip_verify: false
            },
            key_prefix: KeyPrefix::new("ostrel:").unwrap(),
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
        urls(&redis),
        vec![SecretRef::File(PathBuf::from("/run/secrets/redis-url"))]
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
        BackendTlsConfig {
            enabled: true,
            ca_file: Some(PathBuf::from("/etc/ca.pem")),
            client_cert: None,
            insecure_skip_verify: true
        }
    );
}

#[test]
fn redis_tls_client_cert_is_read_with_its_key_from_a_file() {
    let redis: RedisConfig = parse_section(
        "url_env: U\ntls: { enabled: true, client_cert: { cert_file: /etc/client.pem, key_file: /run/secrets/client.key } }\n",
    );
    assert_eq!(
        redis.tls.client_cert,
        Some(BackendClientCertConfig {
            cert_file: PathBuf::from("/etc/client.pem"),
            key: SecretRef::File(PathBuf::from("/run/secrets/client.key")),
        })
    );
}

#[test]
fn redis_tls_client_cert_key_is_read_from_an_environment_variable() {
    let client_cert: BackendClientCertConfig =
        parse_section("cert_file: /etc/client.pem\nkey_env: OSTREL_REDIS_CLIENT_KEY\n");
    assert_eq!(
        client_cert.key,
        SecretRef::Env("OSTREL_REDIS_CLIENT_KEY".to_owned())
    );
}

#[test]
fn redis_tls_client_cert_requires_its_cert_file() {
    let error = section_error::<BackendClientCertConfig>("key_file: /run/secrets/client.key\n");
    assert_eq!(error.message(), "missing field `cert_file`");
}

#[test]
fn redis_tls_client_cert_requires_a_key_reference() {
    let error = section_error::<BackendClientCertConfig>("cert_file: /etc/client.pem\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: one of `key_env` or `key_file` is required"
    );
}

#[test]
fn inline_redis_tls_client_key_is_rejected() {
    let error = section_error::<BackendClientCertConfig>(
        "cert_file: /etc/client.pem\nkey: \"-----BEGIN PRIVATE KEY-----\"\n",
    );
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: `key` must not hold a secret inline; reference it with `key_env` or `key_file`"
    );
}

#[test]
fn unknown_redis_tls_client_cert_key_is_rejected() {
    let error = section_error::<BackendClientCertConfig>(
        "cert_file: /etc/client.pem\nkey_file: /k\npassphrase_file: /p\n",
    );
    assert_eq!(
        error.message(),
        "unknown field `passphrase_file`, expected one of cert_file, key, key_env, key_file"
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
fn an_empty_redis_key_prefix_is_rejected() {
    let error = section_error::<RedisConfig>("url_env: U\nkey_prefix: ''\n");

    assert_eq!(
        error.message(),
        "invalid value: string \"\", expected a non-empty key prefix (the Redis key prefix must not be empty)"
    );
}

#[test]
fn backend_kinds_are_named_as_in_config() {
    crate::test_support::assert_named(
        BackendKind::ALL,
        BackendKind::name,
        &["memory", "redis", "postgres"],
    );
}

#[test]
fn redis_modes_are_named_as_in_config() {
    crate::test_support::assert_named(RedisMode::ALL, RedisMode::name, &["standalone", "sentinel"]);
}

#[test]
fn the_postgres_kind_is_read_with_its_section() {
    let backend: BackendConfig =
        parse_section("kind: postgres\npostgres:\n  url_env: OSTREL_POSTGRES_URL\n");
    assert_eq!(backend.kind, BackendKind::Postgres);
    assert_eq!(backend.redis, None);
    assert_eq!(
        backend.postgres.expect("the section is read").url,
        SecretRef::Env("OSTREL_POSTGRES_URL".to_owned())
    );
}

#[test]
fn postgres_defaults_match_the_spec() {
    let postgres: PostgresConfig = parse_section("url_env: OSTREL_POSTGRES_URL\n");
    assert_eq!(
        postgres,
        PostgresConfig {
            url: SecretRef::Env("OSTREL_POSTGRES_URL".to_owned()),
            schema: "ostrel".to_owned(),
            pool_size: 16,
            command_timeout: ConfigDuration::from_secs(2),
            tls: BackendTlsConfig::default(),
            notifications: PostgresNotificationsConfig {
                enabled: true,
                url: None,
                connections: None,
            },
        }
    );
    assert_eq!(postgres.notifications.connections(), 1);
}

#[test]
fn every_postgres_key_is_read() {
    let postgres: PostgresConfig = parse_section(
        "url_file: /run/secrets/postgres-url
schema: tenant_a
pool_size: 4
command_timeout: 750ms
tls: { enabled: true, ca_file: /etc/ca.pem, client_cert: { cert_file: /etc/client.pem, key_env: OSTREL_POSTGRES_CLIENT_KEY }, insecure_skip_verify: true }
notifications: { enabled: true, url_env: OSTREL_POSTGRES_LISTEN_URL, connections: 3 }
",
    );
    assert_eq!(
        postgres,
        PostgresConfig {
            url: SecretRef::File(PathBuf::from("/run/secrets/postgres-url")),
            schema: "tenant_a".to_owned(),
            pool_size: 4,
            command_timeout: ConfigDuration::from_millis(750),
            tls: BackendTlsConfig {
                enabled: true,
                ca_file: Some(PathBuf::from("/etc/ca.pem")),
                client_cert: Some(BackendClientCertConfig {
                    cert_file: PathBuf::from("/etc/client.pem"),
                    key: SecretRef::Env("OSTREL_POSTGRES_CLIENT_KEY".to_owned()),
                }),
                insecure_skip_verify: true,
            },
            notifications: PostgresNotificationsConfig {
                enabled: true,
                url: Some(SecretRef::Env("OSTREL_POSTGRES_LISTEN_URL".to_owned())),
                connections: Some(3),
            },
        }
    );
    assert_eq!(postgres.notifications.connections(), 3);
}

#[test]
fn the_listen_url_may_come_from_a_file() {
    let notifications: PostgresNotificationsConfig =
        parse_section("url_file: /run/secrets/listen-url\n");
    assert_eq!(
        notifications.url,
        Some(SecretRef::File(PathBuf::from("/run/secrets/listen-url")))
    );
    assert!(notifications.enabled);
}

#[test]
fn postgres_url_reference_is_required() {
    let error = section_error::<PostgresConfig>("schema: ostrel\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: one of `url_env` or `url_file` is required"
    );
}

#[test]
fn postgres_url_with_both_env_and_file_is_rejected() {
    let error = section_error::<PostgresConfig>("url_env: U\nurl_file: /u\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: set exactly one of `url_env` and `url_file`, not both"
    );
}

#[test]
fn inline_postgres_url_is_rejected() {
    let error = section_error::<PostgresConfig>("url: postgres://user:pass@host:5432/db\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: `url` must not hold a secret inline; reference it with `url_env` or `url_file`"
    );
}

#[test]
fn inline_listen_url_is_rejected() {
    let error = section_error::<PostgresNotificationsConfig>("url: postgres://u:p@h:5432/db\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: `url` must not hold a secret inline; reference it with `url_env` or `url_file`"
    );
}

#[test]
fn listen_url_with_both_env_and_file_is_rejected() {
    let error = section_error::<PostgresNotificationsConfig>("url_env: U\nurl_file: /u\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: set exactly one of `url_env` and `url_file`, not both"
    );
}

#[test]
fn an_unknown_postgres_key_is_rejected() {
    let error = section_error::<PostgresConfig>("url_env: U\nsslmode: require\n");
    assert_eq!(
        error.message(),
        "unknown field `sslmode`, expected one of url, url_env, url_file, schema, pool_size, command_timeout, tls, notifications"
    );
}

#[test]
fn an_unknown_notifications_key_is_rejected() {
    let error = section_error::<PostgresNotificationsConfig>("channels: 4\n");
    assert_eq!(
        error.message(),
        "unknown field `channels`, expected one of enabled, url, url_env, url_file, connections"
    );
}

#[test]
fn a_redis_key_in_the_postgres_section_is_rejected() {
    let error = section_error::<PostgresConfig>("url_env: U\nkey_prefix: x\n");
    assert_eq!(
        error.message(),
        "unknown field `key_prefix`, expected one of url, url_env, url_file, schema, pool_size, command_timeout, tls, notifications"
    );
}

#[test]
fn a_unitless_postgres_command_timeout_is_rejected() {
    let error = section_error::<PostgresConfig>("url_env: U\ncommand_timeout: \"30\"\n");
    assert_eq!(
        error.message(),
        "invalid value: string \"30\", expected a duration such as \"30s\" (duration `30` has no unit; use ms, s, m, h or d, as in \"30s\")"
    );
}

#[test]
fn a_negative_postgres_pool_size_is_rejected() {
    let error = section_error::<PostgresConfig>("url_env: U\npool_size: -1\n");
    assert_eq!(error.message(), "invalid u32");
}

#[test]
fn postgres_secrets_serialize_as_references_never_as_values() {
    let postgres: PostgresConfig = parse_section(
        "url_env: OSTREL_POSTGRES_URL
tls: { enabled: true, client_cert: { cert_file: /etc/client.pem, key_file: /run/client.key } }
notifications: { url_file: /run/listen-url, connections: 2 }
",
    );
    assert_eq!(
        serde_json::to_value(&postgres).expect("the section serializes"),
        serde_json::json!({
            "url_env": "OSTREL_POSTGRES_URL",
            "schema": "ostrel",
            "pool_size": 16,
            "command_timeout": "2s",
            "tls": {
                "enabled": true,
                "ca_file": null,
                "client_cert": { "cert_file": "/etc/client.pem", "key_file": "/run/client.key" },
                "insecure_skip_verify": false
            },
            "notifications": {
                "enabled": true,
                "url_file": "/run/listen-url",
                "connections": 2
            }
        })
    );
}

#[test]
fn a_serialized_postgres_section_reads_back_as_itself() {
    let shapes = [
        ("the default, with no notifications key", "url_env: U\n"),
        (
            "notifications enabled with explicit connections",
            "url_env: U\nnotifications: { enabled: true, connections: 3 }\n",
        ),
        (
            "notifications enabled with a listen url",
            "url_env: U\nnotifications: { url_env: L }\n",
        ),
        (
            "notifications disabled",
            "url_env: U\nnotifications: { enabled: false }\ntls: { enabled: true }\n",
        ),
    ];
    for (shape, yaml) in shapes {
        let postgres: PostgresConfig = parse_section(yaml);
        let again: PostgresConfig =
            serde_json::from_value(serde_json::to_value(&postgres).expect("serializes"))
                .expect("reads back");
        assert_eq!(again, postgres, "{shape}");
    }
}

#[test]
fn a_notifications_section_serializes_the_effective_connections_only_while_enabled() {
    let enabled: PostgresNotificationsConfig = parse_section("{}");
    assert_eq!(
        serde_json::to_value(&enabled).expect("serializes"),
        serde_json::json!({ "enabled": true, "connections": 1 })
    );
    let disabled: PostgresNotificationsConfig = parse_section("enabled: false\n");
    assert_eq!(
        serde_json::to_value(&disabled).expect("serializes"),
        serde_json::json!({ "enabled": false })
    );
}

#[test]
fn writing_the_default_connections_is_the_same_config_as_leaving_them_out() {
    let left_out: PostgresNotificationsConfig = parse_section("{}");
    let written: PostgresNotificationsConfig = parse_section("connections: 1\n");
    assert_eq!(left_out, written);
    let other: PostgresNotificationsConfig = parse_section("connections: 2\n");
    assert_ne!(left_out, other);
}

#[test]
fn the_effective_rendering_of_default_notifications_shows_the_listen_connections_and_reads_back() {
    let postgres: PostgresConfig = parse_section("url_env: U\n");
    let rendered = serde_json::to_value(&postgres).expect("serializes");
    assert_eq!(
        rendered["notifications"],
        serde_json::json!({ "enabled": true, "connections": 1 })
    );
    let again: PostgresConfig = serde_json::from_value(rendered).expect("reads back");
    assert_eq!(again, postgres);
}

#[test]
fn redis_shards_are_read_in_order_each_by_its_own_reference() {
    let redis: RedisConfig = parse_section(
        "shards:\n  - url_env: SHARD_A\n  - url_file: /run/secrets/shard-b\n  - url_env: SHARD_C\n",
    );
    assert_eq!(
        urls(&redis),
        vec![
            SecretRef::Env("SHARD_A".to_owned()),
            SecretRef::File(PathBuf::from("/run/secrets/shard-b")),
            SecretRef::Env("SHARD_C".to_owned()),
        ]
    );
}

#[test]
fn redis_one_shard_in_a_list_is_the_one_endpoint_of_the_plain_key() {
    let listed: RedisConfig = parse_section("shards:\n  - url_env: OSTREL_REDIS_URL\n");
    let plain: RedisConfig = parse_section("url_env: OSTREL_REDIS_URL\n");
    assert_eq!(listed, plain);
}

#[test]
fn redis_shards_beside_a_url_reference_are_rejected() {
    let error = section_error::<RedisConfig>("url_env: U\nshards:\n  - url_env: A\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: `shards` replaces `url_env` and `url_file`; set either the one or the others"
    );
}

#[test]
fn redis_a_shard_without_a_url_reference_is_rejected() {
    let error = section_error::<RedisConfig>("shards:\n  - {}\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: one of `url_env` or `url_file` is required"
    );
}

#[test]
fn redis_a_shard_holding_its_url_inline_is_rejected() {
    let error = section_error::<RedisConfig>("shards:\n  - url: redis://h:6379\n");
    assert_eq!(
        error.message(),
        "invalid value: map, expected a valid secret reference: `url` must not hold a secret inline; reference it with `url_env` or `url_file`"
    );
}

#[test]
fn redis_an_empty_shard_list_is_read_as_empty_for_validation_to_refuse() {
    let redis: RedisConfig = parse_section("shards: []\n");
    assert_eq!(urls(&redis), Vec::<SecretRef>::new());
}

#[test]
fn redis_shards_are_written_back_as_the_list_and_one_endpoint_as_the_plain_key() {
    let listed: RedisConfig = parse_section("shards:\n  - url_env: A\n  - url_env: B\n");
    let written = serde_json::to_value(&listed).unwrap();
    assert_eq!(
        written["shards"],
        serde_json::json!([{ "url_env": "A" }, { "url_env": "B" }])
    );
    assert!(written.get("url_env").is_none());
    let plain: RedisConfig = parse_section("url_env: A\n");
    let written = serde_json::to_value(&plain).unwrap();
    assert_eq!(written["url_env"], "A");
    assert!(written.get("shards").is_none());
}

#[test]
fn a_shard_may_set_the_options_that_identify_and_connect_to_it() {
    let redis: RedisConfig = parse_section(
        "shards:\n  - url_env: A\n  - url_env: B\n    pool_size: 4\n    tls: { enabled: true, ca_file: /etc/ca.pem }\n    mode: sentinel\n    sentinel: { master_name: m1, nodes: [\"s-0:26379\"], password_env: SP }\n",
    );
    let [plain, special] = redis.endpoints.as_slice() else {
        panic!("two endpoints expected");
    };
    assert_eq!(plain, &RedisEndpoint::new(SecretRef::Env("A".to_owned())));
    assert_eq!(special.url, SecretRef::Env("B".to_owned()));
    assert_eq!(special.pool_size, Some(4));
    assert_eq!(special.mode, Some(RedisMode::Sentinel));
    assert_eq!(
        special.tls,
        Some(BackendTlsConfig {
            enabled: true,
            ca_file: Some(PathBuf::from("/etc/ca.pem")),
            client_cert: None,
            insecure_skip_verify: false,
        })
    );
    let sentinel = special.sentinel.as_ref().expect("sentinel set");
    assert_eq!(sentinel.master_name, "m1");
    assert_eq!(sentinel.password, Some(SecretRef::Env("SP".to_owned())));
}

#[test]
fn a_shard_without_options_has_the_options_of_the_section() {
    let redis: RedisConfig = parse_section(
        "pool_size: 7\ntls: { enabled: true }\nshards:\n  - url_env: A\n  - url_env: B\n    pool_size: 3\n",
    );
    let [first, second] = redis.endpoints.as_slice() else {
        panic!("two endpoints expected");
    };
    let first = redis.options_of(first);
    assert_eq!(
        (first.pool_size, first.tls.enabled, first.mode),
        (7, true, RedisMode::Standalone)
    );
    let second = redis.options_of(second);
    assert_eq!((second.pool_size, second.tls.enabled), (3, true));
}

#[test]
fn a_shard_refuses_each_option_the_cluster_shares_naming_the_key() {
    for key in [
        "command_timeout: 1s",
        "key_prefix: x",
        "pubsub_connections: 2",
    ] {
        let error = section_error::<RedisConfig>(&format!(
            "shards:\n  - url_env: A\n  - url_env: B\n    {key}\n"
        ));
        let name = key.split(':').next().unwrap();
        assert_eq!(
            error.message(),
            format!(
                "invalid value: map, expected a valid secret reference: `{name}` is shared by every shard of backend.redis; set it once on backend.redis, not on a shard"
            )
        );
    }
}

#[test]
fn shard_options_are_written_back_and_a_single_shard_with_options_stays_a_list() {
    let redis: RedisConfig =
        parse_section("shards:\n  - url_env: A\n    pool_size: 4\n    tls: { enabled: true }\n");
    let written = serde_json::to_value(&redis).unwrap();
    assert_eq!(written["shards"][0]["url_env"], "A");
    assert_eq!(written["shards"][0]["pool_size"], 4);
    assert_eq!(written["shards"][0]["tls"]["enabled"], true);
    assert!(written.get("url_env").is_none());
    let again: RedisConfig = serde_json::from_value(written).unwrap();
    assert_eq!(again, redis);
}

#[test]
fn a_shard_without_options_is_written_as_only_its_reference() {
    let redis: RedisConfig = parse_section("shards:\n  - url_env: A\n  - url_env: B\n");
    let written = serde_json::to_value(&redis).unwrap();
    assert_eq!(
        written["shards"],
        serde_json::json!([{ "url_env": "A" }, { "url_env": "B" }])
    );
}
