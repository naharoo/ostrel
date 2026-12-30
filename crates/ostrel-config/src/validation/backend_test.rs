use std::path::PathBuf;

use crate::test_support::{parse_section, valid_config, violation, violations};
use crate::{
    BackendClientCertConfig, BackendKind, ClusterConfig, Condition, ConfigDuration, PostgresConfig,
    RedisConfig, RedisMode, SecretRef, ViolationKind,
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

fn postgres(yaml: &str) -> PostgresConfig {
    parse_section(yaml)
}

fn postgres_backend(postgres: PostgresConfig) -> ClusterConfig {
    let mut config = valid_config();
    config.backend.kind = BackendKind::Postgres;
    config.backend.postgres = Some(postgres);
    config
}

fn plain_postgres() -> PostgresConfig {
    postgres("url_env: OSTREL_POSTGRES_URL")
}

fn at(key: &str, kind: ViolationKind) -> (String, ViolationKind) {
    (key.to_owned(), kind)
}

const NOT_AN_IDENTIFIER: ViolationKind = ViolationKind::InvalidIdentifier;

#[test]
fn accepts_a_postgres_backend_with_every_key_set() {
    assert_eq!(violations(&postgres_backend(plain_postgres())), []);
    let full = postgres(
        "{ url_file: /run/postgres-url, schema: ostrel_b2, pool_size: 1, command_timeout: 1ms, \
           tls: { enabled: true, ca_file: /etc/ca.pem, insecure_skip_verify: true }, \
           notifications: { enabled: true, url_env: OSTREL_POSTGRES_LISTEN_URL, connections: 2 } }",
    );
    assert_eq!(violations(&postgres_backend(full)), []);
}

#[test]
fn polling_only_postgres_is_valid() {
    let polling = postgres("{ url_env: U, notifications: { enabled: false } }");
    assert_eq!(violations(&postgres_backend(polling)), []);
}

#[test]
fn postgres_backend_requires_postgres_section() {
    let mut config = valid_config();
    config.backend.kind = BackendKind::Postgres;
    assert_eq!(
        violations(&config),
        violation(
            "backend.postgres",
            ViolationKind::Required {
                when: Condition::BackendKindIs(BackendKind::Postgres)
            }
        )
    );
}

#[test]
fn memory_backend_rejects_postgres_section() {
    let mut config = valid_config();
    config.backend.postgres = Some(plain_postgres());
    assert_eq!(
        violations(&config),
        violation(
            "backend.postgres",
            ViolationKind::NotAllowed {
                when: Condition::BackendKindIs(BackendKind::Memory)
            }
        )
    );
}

#[test]
fn redis_backend_rejects_postgres_section() {
    let mut config = redis_backend(standalone());
    config.backend.postgres = Some(plain_postgres());
    assert_eq!(
        violations(&config),
        violation(
            "backend.postgres",
            ViolationKind::NotAllowed {
                when: Condition::BackendKindIs(BackendKind::Redis)
            }
        )
    );
}

#[test]
fn postgres_backend_rejects_redis_section() {
    let mut config = postgres_backend(plain_postgres());
    config.backend.redis = Some(standalone());
    assert_eq!(
        violations(&config),
        violation(
            "backend.redis",
            ViolationKind::NotAllowed {
                when: Condition::BackendKindIs(BackendKind::Postgres)
            }
        )
    );
}

#[test]
fn rejects_zero_pool_size_alone() {
    let mut zeroed = plain_postgres();
    zeroed.pool_size = 0;
    assert_eq!(
        violations(&postgres_backend(zeroed)),
        violation("backend.postgres.pool_size", ViolationKind::NotPositive)
    );
}

#[test]
fn rejects_zero_command_timeout_alone() {
    let mut zeroed = plain_postgres();
    zeroed.command_timeout = ConfigDuration::ZERO;
    assert_eq!(
        violations(&postgres_backend(zeroed)),
        violation(
            "backend.postgres.command_timeout",
            ViolationKind::NotPositive
        )
    );
}

#[test]
fn rejects_zero_listen_connections_alone() {
    let config = postgres_backend(postgres(
        "{ url_env: U, notifications: { connections: 0 } }",
    ));
    assert_eq!(
        violations(&config),
        violation(
            "backend.postgres.notifications.connections",
            ViolationKind::NotPositive
        )
    );
}

#[test]
fn rejects_more_listen_connections_than_postgres_channels() {
    let config = postgres_backend(postgres(
        "{ url_env: U, notifications: { connections: 17 } }",
    ));
    assert_eq!(
        violations(&config),
        violation(
            "backend.postgres.notifications.connections",
            ViolationKind::TooLarge { limit: 16 }
        )
    );
}

#[test]
fn as_many_listen_connections_as_postgres_channels_are_valid() {
    let config = postgres_backend(postgres(
        "{ url_env: U, notifications: { connections: 16 } }",
    ));
    assert_eq!(violations(&config), []);
}

#[test]
fn one_pool_connection_and_one_listen_connection_are_valid() {
    let config = postgres_backend(postgres(
        "{ url_env: U, pool_size: 1, notifications: { connections: 1 } }",
    ));
    assert_eq!(violations(&config), []);
}

#[test]
fn reports_every_illegal_postgres_value_together() {
    let mut zeroed = postgres("{ url_env: U, notifications: { connections: 0 } }");
    zeroed.pool_size = 0;
    zeroed.command_timeout = ConfigDuration::ZERO;
    zeroed.schema = "Ostrel".to_owned();
    assert_eq!(
        violations(&postgres_backend(zeroed)),
        vec![
            at("backend.postgres.schema", NOT_AN_IDENTIFIER),
            at("backend.postgres.pool_size", ViolationKind::NotPositive),
            at(
                "backend.postgres.command_timeout",
                ViolationKind::NotPositive
            ),
            at(
                "backend.postgres.notifications.connections",
                ViolationKind::NotPositive
            ),
        ]
    );
}

fn schema_violations(schema: &str) -> Vec<(String, ViolationKind)> {
    let mut named = plain_postgres();
    named.schema = schema.to_owned();
    violations(&postgres_backend(named))
}

#[test]
fn accepts_plain_schema_names() {
    let longest = format!("a{}", "_".repeat(62));
    assert_eq!(longest.len(), 63);
    for schema in [
        "ostrel",
        "a",
        "_",
        "_ostrel",
        "ostrel_2",
        "o0",
        "prod_eu_1",
        "pg",
        "pgx_data",
        longest.as_str(),
    ] {
        assert_eq!(
            schema_violations(schema),
            [],
            "{schema:?} is a plain identifier"
        );
    }
}

#[test]
fn rejects_an_empty_schema_as_empty() {
    assert_eq!(
        schema_violations(""),
        violation("backend.postgres.schema", ViolationKind::Empty)
    );
}

#[test]
fn rejects_a_schema_of_sixty_four_bytes() {
    let too_long = format!("a{}", "_".repeat(63));
    assert_eq!(too_long.len(), 64);
    assert_eq!(
        schema_violations(&too_long),
        violation("backend.postgres.schema", NOT_AN_IDENTIFIER)
    );
}

#[test]
fn rejects_schema_names_that_are_not_plain_identifiers() {
    for schema in [
        "Ostrel",
        "oStrel",
        "1ostrel",
        "0",
        "ostrel-b",
        "ostrel.b",
        "ostrel b",
        " ostrel",
        "ostrel ",
        "ostrel\"",
        "\"ostrel\"",
        "ostrel;",
        "ostrel'",
        "ost$rel",
        "ostrél",
        "ostrel\n",
        "pg_catalog",
        "pg_",
        "pg_ostrel",
    ] {
        assert_eq!(
            schema_violations(schema),
            violation("backend.postgres.schema", NOT_AN_IDENTIFIER),
            "{schema:?} is refused"
        );
    }
}

#[test]
fn postgres_tls_settings_require_tls_enabled() {
    let mut plain = plain_postgres();
    plain.tls.ca_file = Some(PathBuf::from("/etc/ca.pem"));
    plain.tls.client_cert = Some(BackendClientCertConfig {
        cert_file: PathBuf::from("/etc/client.pem"),
        key: SecretRef::File(PathBuf::from("/run/secrets/client.key")),
    });
    plain.tls.insecure_skip_verify = true;
    let disabled = ViolationKind::NotAllowed {
        when: Condition::PostgresTlsDisabled,
    };
    assert_eq!(
        violations(&postgres_backend(plain)),
        vec![
            at("backend.postgres.tls.ca_file", disabled.clone()),
            at("backend.postgres.tls.client_cert", disabled.clone()),
            at("backend.postgres.tls.insecure_skip_verify", disabled),
        ]
    );
}

#[test]
fn postgres_tls_settings_are_valid_with_tls_enabled() {
    let secure = postgres(
        "{ url_env: U, tls: { enabled: true, ca_file: /etc/ca.pem, client_cert: { cert_file: /c.pem, key_file: /k.pem } } }",
    );
    assert_eq!(violations(&postgres_backend(secure)), []);
}

fn notifications_disabled() -> ViolationKind {
    ViolationKind::NotAllowed {
        when: Condition::PostgresNotificationsDisabled,
    }
}

#[test]
fn a_listen_url_beside_disabled_notifications_is_refused() {
    for url in ["url_env: L", "url_file: /run/listen-url"] {
        let config = postgres_backend(postgres(&format!(
            "{{ url_env: U, notifications: {{ enabled: false, {url} }} }}"
        )));
        assert_eq!(
            violations(&config),
            violation(
                "backend.postgres.notifications.url",
                notifications_disabled()
            ),
            "{url}"
        );
    }
}

#[test]
fn listen_connections_beside_disabled_notifications_are_refused() {
    let config = postgres_backend(postgres(
        "{ url_env: U, notifications: { enabled: false, connections: 2 } }",
    ));
    assert_eq!(
        violations(&config),
        violation(
            "backend.postgres.notifications.connections",
            notifications_disabled()
        )
    );
}

#[test]
fn the_default_listen_connections_set_beside_disabled_notifications_are_still_refused() {
    let config = postgres_backend(postgres(
        "{ url_env: U, notifications: { enabled: false, connections: 1 } }",
    ));
    assert_eq!(
        violations(&config),
        violation(
            "backend.postgres.notifications.connections",
            notifications_disabled()
        )
    );
}

#[test]
fn a_listen_url_and_connections_beside_disabled_notifications_are_both_named() {
    let config = postgres_backend(postgres(
        "{ url_env: U, notifications: { enabled: false, url_env: L, connections: 0 } }",
    ));
    assert_eq!(
        violations(&config),
        vec![
            at(
                "backend.postgres.notifications.url",
                notifications_disabled()
            ),
            at(
                "backend.postgres.notifications.connections",
                notifications_disabled()
            ),
        ]
    );
}

#[test]
fn a_listen_url_and_connections_beside_enabled_notifications_are_valid() {
    let config = postgres_backend(postgres(
        "{ url_env: U, notifications: { enabled: true, url_file: /l, connections: 3 } }",
    ));
    assert_eq!(violations(&config), []);
}

#[test]
fn redis_refuses_an_empty_shard_list() {
    let config = redis_backend(redis("shards: []"));
    assert_eq!(
        violations(&config),
        violation("backend.redis.shards", ViolationKind::Empty)
    );
}

#[test]
fn redis_refuses_a_shard_named_twice_by_the_same_reference() {
    let config = redis_backend(redis(
        "shards: [{ url_env: A }, { url_env: B }, { url_env: A }]",
    ));
    assert_eq!(
        violations(&config),
        violation(
            "backend.redis.shards[2].url",
            ViolationKind::Duplicate {
                first_key: "backend.redis.shards[0].url".to_owned()
            }
        )
    );
}

#[test]
fn redis_accepts_several_shards_each_following_its_own_sentinel() {
    let config = redis_backend(redis(
        "{ shards: [\
           { url_env: A, mode: sentinel, sentinel: { master_name: m0, nodes: [\"s-0:26379\"] } }, \
           { url_env: B, mode: sentinel, sentinel: { master_name: m1, nodes: [\"s-1:26379\"] } }] }",
    ));
    assert_eq!(violations(&config), []);
}

#[test]
fn redis_accepts_a_sentinel_shard_beside_a_standalone_one() {
    let config = redis_backend(redis(
        "{ shards: [{ url_env: A }, \
           { url_env: B, mode: sentinel, sentinel: { master_name: m1, nodes: [\"s-1:26379\"] } }] }",
    ));
    assert_eq!(violations(&config), []);
}

#[test]
fn redis_refuses_a_sentinel_shard_without_a_sentinel_section() {
    let config = redis_backend(redis(
        "{ shards: [{ url_env: A }, { url_env: B, mode: sentinel }] }",
    ));
    assert_eq!(
        violations(&config),
        violation(
            "backend.redis.shards[1].sentinel",
            ViolationKind::Required {
                when: Condition::RedisShardModeIs(RedisMode::Sentinel)
            }
        )
    );
}

#[test]
fn redis_refuses_a_sentinel_section_on_a_standalone_shard() {
    let config = redis_backend(redis(
        "{ shards: [{ url_env: A, sentinel: { master_name: m0, nodes: [\"s-0:26379\"] } }, { url_env: B }] }",
    ));
    assert_eq!(
        violations(&config),
        violation(
            "backend.redis.shards[0].sentinel",
            ViolationKind::NotAllowed {
                when: Condition::RedisShardModeIs(RedisMode::Standalone)
            }
        )
    );
}

#[test]
fn redis_refuses_a_sentinel_shard_naming_no_master_or_no_sentinels() {
    let config = redis_backend(redis(
        "{ shards: [{ url_env: A }, { url_env: B, mode: sentinel, sentinel: { master_name: \"\", nodes: [] } }] }",
    ));
    let found = violations(&config);
    assert_eq!(
        found
            .iter()
            .map(|(key, _)| key.as_str())
            .collect::<Vec<_>>(),
        [
            "backend.redis.shards[1].sentinel.master_name",
            "backend.redis.shards[1].sentinel.nodes"
        ]
    );
}

#[test]
fn redis_refuses_a_zero_pool_size_on_a_shard_naming_it() {
    let config = redis_backend(redis(
        "{ shards: [{ url_env: A }, { url_env: B, pool_size: 0 }] }",
    ));
    assert_eq!(
        violations(&config),
        violation(
            "backend.redis.shards[1].pool_size",
            ViolationKind::NotPositive
        )
    );
}

#[test]
fn redis_reports_an_inherited_zero_pool_size_once_under_the_section() {
    let config = redis_backend(redis(
        "{ pool_size: 0, shards: [{ url_env: A }, { url_env: B }, { url_env: C, pool_size: 2 }] }",
    ));
    assert_eq!(
        violations(&config),
        violation("backend.redis.pool_size", ViolationKind::NotPositive)
    );
}

#[test]
fn redis_reports_an_inherited_empty_sentinel_once_under_the_section() {
    let config = redis_backend(redis(
        "{ mode: sentinel, sentinel: { master_name: \"\", nodes: [\"s-0:26379\"] }, \
           shards: [{ url_env: A }, { url_env: B }] }",
    ));
    assert_eq!(
        violations(&config),
        violation("backend.redis.sentinel.master_name", ViolationKind::Empty)
    );
}

#[test]
fn redis_reports_inherited_tls_settings_without_tls_once_under_the_section() {
    let config = redis_backend(redis(
        "{ tls: { ca_file: /etc/ca.pem }, shards: [{ url_env: A }, { url_env: B }] }",
    ));
    assert_eq!(
        violations(&config),
        violation(
            "backend.redis.tls.ca_file",
            ViolationKind::NotAllowed {
                when: Condition::RedisTlsDisabled
            }
        )
    );
}

#[test]
fn redis_reports_an_inherited_sentinel_mode_without_sentinels_once_under_the_section() {
    let config = redis_backend(redis(
        "{ mode: sentinel, shards: [{ url_env: A }, { url_env: B }] }",
    ));
    assert_eq!(
        violations(&config),
        violation(
            "backend.redis.sentinel",
            ViolationKind::Required {
                when: Condition::RedisModeIs(RedisMode::Sentinel)
            }
        )
    );
}

#[test]
fn redis_reports_an_inherited_sentinel_section_under_standalone_mode_once_under_the_section() {
    let config = redis_backend(redis(
        "{ sentinel: { master_name: m, nodes: [\"s-0:26379\"] }, shards: [{ url_env: A }, { url_env: B }] }",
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
fn redis_refuses_a_standalone_shard_under_a_sentinel_section_naming_the_shard() {
    let config = redis_backend(redis(
        "{ mode: sentinel, sentinel: { master_name: m, nodes: [\"s-0:26379\"] }, \
           shards: [{ url_env: A }, { url_env: B, mode: standalone }] }",
    ));
    assert_eq!(
        violations(&config),
        violation(
            "backend.redis.shards[1].sentinel",
            ViolationKind::NotAllowed {
                when: Condition::RedisShardModeIs(RedisMode::Standalone)
            }
        )
    );
}

#[test]
fn redis_refuses_tls_settings_on_a_shard_whose_tls_is_off() {
    let config = redis_backend(redis(
        "{ tls: { enabled: true }, shards: [{ url_env: A }, { url_env: B, tls: { ca_file: /etc/ca.pem } }] }",
    ));
    assert_eq!(
        violations(&config),
        violation(
            "backend.redis.shards[1].tls.ca_file",
            ViolationKind::NotAllowed {
                when: Condition::RedisShardTlsDisabled
            }
        )
    );
}

#[test]
fn redis_accepts_one_shard_beside_sentinel_mode() {
    let config = redis_backend(redis(
        "{ shards: [{ url_env: A }], mode: sentinel, \
           sentinel: { master_name: ostrel, nodes: [\"s-0:26379\"] } }",
    ));
    assert_eq!(violations(&config), []);
}

#[test]
fn redis_an_env_and_a_file_reference_are_two_endpoints() {
    let config = redis_backend(redis("shards: [{ url_env: A }, { url_file: A }]"));
    assert_eq!(violations(&config), []);
}

#[test]
fn redis_accepts_as_many_shards_as_there_are_slots_and_refuses_one_more() {
    let list = |count: usize| {
        let shards: Vec<String> = (0..count).map(|n| format!("{{ url_env: S{n} }}")).collect();
        redis(&format!(
            "{{ shards: [{}], command_timeout: 1ms }}",
            shards.join(", ")
        ))
    };
    assert_eq!(violations(&redis_backend(list(1024))), []);
    assert_eq!(
        violations(&redis_backend(list(1025))),
        violation(
            "backend.redis.shards",
            ViolationKind::TooLarge { limit: 1024 }
        )
    );
}

fn two_shards(command_timeout: &str) -> RedisConfig {
    redis(&format!(
        "{{ shards: [{{ url_env: A }}, {{ url_env: B }}], command_timeout: {command_timeout} }}"
    ))
}

#[test]
fn rejects_a_command_timeout_no_contract_deletion_across_the_shards_can_be_bounded_by() {
    assert_eq!(violations(&redis_backend(two_shards("2s"))), []);
    assert_eq!(
        violations(&redis_backend(two_shards("10m"))),
        violation(
            "backend.redis.command_timeout",
            ViolationKind::TooLongForContractDeletion {
                shards: 2,
                limit_secs: 1_800
            }
        )
    );
}

#[test]
fn a_single_shard_deletes_contracts_without_a_closure_so_its_command_timeout_is_not_bounded_by_one()
{
    let one = redis("{ url_env: OSTREL_REDIS_URL, command_timeout: 10m }");
    assert_eq!(violations(&redis_backend(one)), []);
}
