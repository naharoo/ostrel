use std::path::PathBuf;

use ostrel_config::{
    BackendClientCertConfig, BackendTlsConfig, ConfigDuration, RedisEndpoint, RedisMode, SecretRef,
    SentinelConfig,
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
        endpoints: vec![RedisEndpoint::new(SecretRef::Env("REDIS_URL".to_owned()))],
        mode: RedisMode::Standalone,
        sentinel: None,
        tls: BackendTlsConfig::default(),
        key_prefix: KeyPrefix::new("ostrel:").unwrap(),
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
        tls: BackendTlsConfig {
            enabled: true,
            ..BackendTlsConfig::default()
        },
        ..config
    }
}

fn tls_skipping_the_server_check(config: RedisConfig) -> RedisConfig {
    RedisConfig {
        tls: BackendTlsConfig {
            enabled: true,
            insecure_skip_verify: true,
            ..BackendTlsConfig::default()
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

fn sharded_config(count: usize) -> RedisConfig {
    RedisConfig {
        endpoints: (0..count)
            .map(|n| RedisEndpoint::new(SecretRef::Env(format!("SHARD_{n}"))))
            .collect(),
        ..standalone_config()
    }
}

fn shard_urls(urls: &[&str]) -> FakeSecrets {
    urls.iter()
        .enumerate()
        .fold(FakeSecrets::default(), |secrets, (n, url)| {
            secrets.with_env(&format!("SHARD_{n}"), url)
        })
}

fn shards_from_config(
    config: &RedisConfig,
    secrets: &FakeSecrets,
) -> Result<Vec<RedisSettings>, SettingsError> {
    secrets.as_source(|source| RedisSettings::shards_from_config(config, source))
}

#[test]
fn one_endpoint_in_the_shard_list_gives_the_settings_the_plain_config_gives() {
    let secrets = redis_url("redis://ostrel:s3cret@redis-0:6380/2");
    let plain = from_config(&standalone_config(), &secrets).unwrap();
    let listed = shards_from_config(&standalone_config(), &secrets).unwrap();

    assert_eq!(listed.len(), 1);
    assert_eq!(
        standalone_info(&listed[0]).addr(),
        standalone_info(&plain).addr()
    );
    assert_eq!(listed[0].key_prefix, plain.key_prefix);
    assert_eq!(listed[0].pool_size, plain.pool_size);
    assert_eq!(listed[0].command_timeout, plain.command_timeout);
}

#[test]
fn each_endpoint_gives_the_settings_of_one_shard_in_order_with_the_shared_options() {
    let config = RedisConfig {
        pool_size: 4,
        ..sharded_config(3)
    };
    let secrets = shard_urls(&[
        "redis://redis-a:6379",
        "redis://redis-b:6380",
        "redis://redis-c",
    ]);

    let settings = shards_from_config(&config, &secrets).unwrap();

    let addresses: Vec<_> = settings
        .iter()
        .map(|settings| standalone_info(settings).addr().clone())
        .collect();
    assert_eq!(
        addresses,
        [
            ConnectionAddr::Tcp("redis-a".to_owned(), 6379),
            ConnectionAddr::Tcp("redis-b".to_owned(), 6380),
            ConnectionAddr::Tcp("redis-c".to_owned(), 6379),
        ]
    );
    assert!(
        settings
            .iter()
            .all(|settings| settings.pool_size == NonZeroU32::new(4).unwrap())
    );
}

#[test]
fn an_empty_endpoint_list_is_refused() {
    let config = sharded_config(0);
    assert_eq!(
        shards_from_config(&config, &FakeSecrets::default()).unwrap_err(),
        SettingsError::NoShards
    );
    assert_eq!(
        from_config(&config, &FakeSecrets::default()).unwrap_err(),
        SettingsError::NoShards
    );
}

#[test]
fn two_endpoints_that_resolve_to_one_url_are_refused_naming_both() {
    let secrets = shard_urls(&[
        "redis://redis-a:6379",
        "redis://redis-b:6379",
        "redis://redis-a:6379",
    ]);
    assert_eq!(
        shards_from_config(&sharded_config(3), &secrets).unwrap_err(),
        SettingsError::DuplicateShard {
            first: 0,
            second: 2
        }
    );
}

#[test]
fn two_endpoints_that_are_one_server_and_database_written_differently_are_refused() {
    let spellings = [
        ("redis://redis-a:6379", "redis://redis-a:6379/0"),
        ("redis://redis-a:6379", "redis://:s3cret@redis-a:6379"),
        (
            "redis://redis-a:6379",
            "redis://ostrel:s3cret@redis-a:6379/0",
        ),
        ("redis://redis-a", "redis://redis-a:6379"),
        ("redis://redis-a:6379", "redis://REDIS-A:6379"),
        (
            "redis://redis-a:6379/3",
            "redis://redis-a:6379/3?protocol=resp3",
        ),
        ("redis://redis-a:6379", "rediss://redis-a:6379"),
    ];
    for (first, second) in spellings {
        let secrets = shard_urls(&[first, second]);
        assert_eq!(
            shards_from_config(&sharded_config(2), &secrets).unwrap_err(),
            SettingsError::DuplicateShard {
                first: 0,
                second: 1
            },
            "{first} and {second}"
        );
    }
}

#[test]
fn two_endpoints_of_one_server_in_different_databases_are_two_shards() {
    let secrets = shard_urls(&["redis://redis-a:6379/0", "redis://redis-a:6379/1"]);

    let settings = shards_from_config(&sharded_config(2), &secrets).unwrap();

    assert_eq!(settings.len(), 2);
}

#[test]
fn two_endpoints_of_different_ports_or_hosts_are_two_shards() {
    let secrets = shard_urls(&[
        "redis://redis-a:6379",
        "redis://redis-a:6380",
        "redis://redis-b:6379",
    ]);

    let settings = shards_from_config(&sharded_config(3), &secrets).unwrap();

    assert_eq!(settings.len(), 3);
}

#[test]
fn a_shard_whose_url_cannot_be_read_is_named_by_its_place() {
    let secrets = FakeSecrets::default().with_env("SHARD_0", "redis://redis-a");
    assert_eq!(
        shards_from_config(&sharded_config(2), &secrets).unwrap_err(),
        SettingsError::ShardOwn {
            index: 1,
            fault: Box::new(SettingsError::Url(SecretResolutionError::EnvVarNotSet {
                var: "SHARD_1".to_owned()
            })),
        }
    );
}

#[test]
fn a_shard_whose_url_is_invalid_is_named_by_its_place() {
    let secrets = shard_urls(&["redis://redis-a", "http://redis-b"]);
    let error = shards_from_config(&sharded_config(2), &secrets).unwrap_err();
    let SettingsError::ShardOwn { index: 1, fault } = &error else {
        panic!("expected shard 1 to be named, got {error:?}");
    };
    assert!(matches!(**fault, SettingsError::InvalidUrl { .. }));
}

fn sentinel_of(master: &str) -> SentinelConfig {
    SentinelConfig {
        master_name: master.to_owned(),
        nodes: vec![format!("{master}-sentinel:26379").parse().unwrap()],
        password: None,
    }
}

fn following(endpoint: RedisEndpoint, master: &str) -> RedisEndpoint {
    RedisEndpoint {
        mode: Some(RedisMode::Sentinel),
        sentinel: Some(sentinel_of(master)),
        ..endpoint
    }
}

#[test]
fn several_endpoints_that_inherit_one_sentinel_are_one_keyspace_and_refused() {
    let config = RedisConfig {
        endpoints: sharded_config(2).endpoints,
        ..sentinel_config()
    };
    let secrets = shard_urls(&["redis://redis-a", "redis://redis-b"])
        .with_env("SENTINEL_PASSWORD", "sentinel-secret");
    assert_eq!(
        shards_from_config(&config, &secrets).unwrap_err(),
        SettingsError::DuplicateShard {
            first: 0,
            second: 1
        }
    );
}

#[test]
fn shards_that_follow_one_master_name_on_different_sentinels_are_distinct_shards() {
    let mut config = sharded_config(2);
    config.endpoints = config
        .endpoints
        .into_iter()
        .zip(["cluster-a-sentinel:26379", "cluster-b-sentinel:26379"])
        .map(|(endpoint, node)| RedisEndpoint {
            mode: Some(RedisMode::Sentinel),
            sentinel: Some(SentinelConfig {
                master_name: "mymaster".to_owned(),
                nodes: vec![node.parse().unwrap()],
                password: None,
            }),
            ..endpoint
        })
        .collect();
    let secrets = shard_urls(&["redis://redis-a", "redis://redis-b"]);
    let shards = shards_from_config(&config, &secrets).unwrap();
    assert_eq!(shards.len(), 2);
}

#[test]
fn shards_that_follow_one_master_name_on_the_same_sentinels_in_any_order_are_one_keyspace() {
    let sentinel = |nodes: [&str; 2]| SentinelConfig {
        master_name: "mymaster".to_owned(),
        nodes: nodes.map(|node| node.parse().unwrap()).to_vec(),
        password: None,
    };
    let mut config = sharded_config(2);
    config.endpoints = config
        .endpoints
        .into_iter()
        .zip([
            sentinel(["sentinel-0:26379", "sentinel-1:26379"]),
            sentinel(["Sentinel-1:26379", "sentinel-0:26379"]),
        ])
        .map(|(endpoint, sentinel)| RedisEndpoint {
            mode: Some(RedisMode::Sentinel),
            sentinel: Some(sentinel),
            ..endpoint
        })
        .collect();
    let secrets = shard_urls(&["redis://redis-a", "redis://redis-b"]);
    assert_eq!(
        shards_from_config(&config, &secrets).unwrap_err(),
        SettingsError::DuplicateShard {
            first: 0,
            second: 1
        }
    );
}

fn two_sentinel_shards(
    first: &[&str],
    second: &[&str],
) -> Result<Vec<RedisSettings>, SettingsError> {
    let sentinel = |nodes: &[&str]| SentinelConfig {
        master_name: "mymaster".to_owned(),
        nodes: nodes.iter().map(|node| node.parse().unwrap()).collect(),
        password: None,
    };
    let mut config = sharded_config(2);
    config.endpoints = config
        .endpoints
        .into_iter()
        .zip([sentinel(first), sentinel(second)])
        .map(|(endpoint, sentinel)| RedisEndpoint {
            mode: Some(RedisMode::Sentinel),
            sentinel: Some(sentinel),
            ..endpoint
        })
        .collect();
    let secrets = shard_urls(&["redis://redis-a", "redis://redis-b"]);
    shards_from_config(&config, &secrets)
}

#[test]
fn shards_that_follow_one_master_name_on_sentinels_one_list_holds_within_the_other_are_one_keyspace()
 {
    assert_eq!(
        two_sentinel_shards(
            &["s0:26379", "s1:26379", "s2:26379"],
            &["s0:26379", "s1:26379"]
        )
        .unwrap_err(),
        SettingsError::DuplicateShard {
            first: 0,
            second: 1
        }
    );
}

#[test]
fn shards_that_follow_one_master_name_on_sentinels_that_share_a_node_are_one_keyspace() {
    assert_eq!(
        two_sentinel_shards(&["s0:26379", "s1:26379"], &["s1:26379", "s2:26379"]).unwrap_err(),
        SettingsError::DuplicateShard {
            first: 0,
            second: 1
        }
    );
}

#[test]
fn shards_that_follow_one_master_name_on_sentinels_that_share_no_node_are_two_shards() {
    let shards = two_sentinel_shards(&["s0:26379", "s1:26379"], &["s2:26379", "s3:26379"]).unwrap();
    assert_eq!(shards.len(), 2);
}

#[test]
fn each_shard_follows_the_master_of_its_own_sentinel() {
    let mut config = sharded_config(2);
    config.endpoints = config
        .endpoints
        .into_iter()
        .zip(["master-0", "master-1"])
        .map(|(endpoint, master)| following(endpoint, master))
        .collect();
    let secrets = shard_urls(&["redis://redis-a", "redis://redis-b"]);
    let shards = shards_from_config(&config, &secrets).unwrap();
    assert_eq!(
        shards
            .iter()
            .map(RedisSettings::endpoint)
            .collect::<Vec<_>>(),
        ["sentinel:master-0", "sentinel:master-1"]
    );
}

#[test]
fn a_sentinel_shard_beside_a_standalone_one_reaches_only_its_own_master() {
    let mut config = sharded_config(2);
    config.endpoints[1] = following(config.endpoints[1].clone(), "master-1");
    let secrets = shard_urls(&["redis://redis-a:6380", "redis://redis-b"]);
    let shards = shards_from_config(&config, &secrets).unwrap();
    assert!(matches!(shards[0].target, RedisTarget::Standalone(_)));
    assert!(matches!(shards[1].target, RedisTarget::Sentinel { .. }));
    assert_eq!(shards[0].endpoint(), "redis-a:6380");
    assert_eq!(shards[1].endpoint(), "sentinel:master-1");
}

#[test]
fn a_shards_pool_size_reaches_only_that_shard() {
    let mut config = RedisConfig {
        pool_size: 4,
        ..sharded_config(3)
    };
    config.endpoints[1].pool_size = Some(9);
    let secrets = shard_urls(&["redis://redis-a", "redis://redis-b", "redis://redis-c"]);
    let shards = shards_from_config(&config, &secrets).unwrap();
    assert_eq!(
        shards
            .iter()
            .map(|shard| shard.pool_size.get())
            .collect::<Vec<_>>(),
        [4, 9, 4]
    );
}

#[test]
fn a_shards_zero_pool_size_is_refused_naming_the_shard() {
    let mut config = sharded_config(2);
    config.endpoints[1].pool_size = Some(0);
    let secrets = shard_urls(&["redis://redis-a", "redis://redis-b"]);
    assert_eq!(
        shards_from_config(&config, &secrets).unwrap_err(),
        SettingsError::ShardOwn {
            index: 1,
            fault: Box::new(SettingsError::ZeroPoolSize)
        }
    );
}

#[test]
fn a_fault_of_a_value_the_shard_sets_names_the_key_of_the_shard() {
    let mut config = sharded_config(3);
    config.endpoints[1].pool_size = Some(0);
    let secrets = shard_urls(&["redis://redis-a", "redis://redis-b", "redis://redis-c"]);
    assert_eq!(
        shards_from_config(&config, &secrets)
            .unwrap_err()
            .to_string(),
        "backend.redis.shards[1].pool_size must be at least 1"
    );
}

#[test]
fn a_shard_url_that_cannot_be_read_is_named_with_its_cause() {
    let secrets = FakeSecrets::default().with_env("SHARD_0", "redis://redis-a");
    assert_eq!(
        shards_from_config(&sharded_config(2), &secrets)
            .unwrap_err()
            .to_string(),
        "cannot read backend.redis.shards[1].url: environment variable `SHARD_1` is not set"
    );
}

#[test]
fn a_sentinel_password_the_shard_sets_names_the_key_of_the_shard() {
    let mut config = sharded_config(2);
    let mut sentinel = sentinel_of("master-0");
    sentinel.password = Some(SecretRef::Env("SENTINEL_PASSWORD_0".to_owned()));
    config.endpoints[0] = RedisEndpoint {
        mode: Some(RedisMode::Sentinel),
        sentinel: Some(sentinel),
        ..config.endpoints[0].clone()
    };
    let secrets = shard_urls(&["redis://redis-a", "redis://redis-b"]);
    assert_eq!(
        shards_from_config(&config, &secrets)
            .unwrap_err()
            .to_string(),
        "cannot read backend.redis.shards[0].sentinel.password: environment variable `SENTINEL_PASSWORD_0` is not set"
    );
}

#[test]
fn tls_settings_the_shard_sets_without_tls_name_the_key_of_the_shard() {
    let mut config = sharded_config(2);
    config.endpoints[1].tls = Some(BackendTlsConfig {
        insecure_skip_verify: true,
        ..BackendTlsConfig::default()
    });
    let secrets = shard_urls(&["redis://redis-a", "redis://redis-b"]);
    assert_eq!(
        shards_from_config(&config, &secrets)
            .unwrap_err()
            .to_string(),
        "backend.redis.shards[1].tls settings need backend.redis.shards[1].tls.enabled"
    );
}

#[test]
fn a_fault_of_a_value_the_shard_inherits_names_the_section_and_the_shard_it_reached() {
    let config = RedisConfig {
        pool_size: 0,
        ..sharded_config(2)
    };
    let secrets = shard_urls(&["redis://redis-a", "redis://redis-b"]);
    assert_eq!(
        shards_from_config(&config, &secrets).unwrap_err(),
        SettingsError::Shard {
            index: 0,
            fault: Box::new(SettingsError::ZeroPoolSize)
        }
    );
}

#[test]
fn a_fault_of_an_inherited_value_prints_its_reason_and_is_not_its_own_source() {
    let config = RedisConfig {
        pool_size: 0,
        ..sharded_config(2)
    };
    let secrets = shard_urls(&["redis://redis-a", "redis://redis-b"]);
    let error = shards_from_config(&config, &secrets).unwrap_err();
    assert_eq!(
        error.to_string(),
        "backend.redis.shards[0]: backend.redis.pool_size must be at least 1"
    );
    assert!(std::error::Error::source(&error).is_none());
}

#[test]
fn a_fault_of_a_value_the_shard_sets_prints_its_causes_once_and_is_not_its_own_source() {
    let secrets = FakeSecrets::default().with_env("SHARD_0", "redis://redis-a");
    let error = shards_from_config(&sharded_config(2), &secrets).unwrap_err();
    assert_eq!(
        error.to_string(),
        "cannot read backend.redis.shards[1].url: environment variable `SHARD_1` is not set"
    );
    assert!(std::error::Error::source(&error).is_none());
}

#[test]
fn a_shards_tls_secures_only_that_shard() {
    let mut config = sharded_config(2);
    config.endpoints[1].tls = Some(BackendTlsConfig {
        enabled: true,
        insecure_skip_verify: true,
        ..BackendTlsConfig::default()
    });
    let secrets = shard_urls(&["redis://redis-a", "redis://redis-b"]);
    let shards = shards_from_config(&config, &secrets).unwrap();
    assert_eq!(shards[0].transport(), Transport::Plaintext);
    assert_eq!(shards[1].transport(), Transport::Tls(ServerCheck::Skip));
}

#[test]
fn a_shard_without_tls_of_its_own_takes_the_tls_of_the_section() {
    let mut config = tls_enabled(sharded_config(2));
    config.endpoints[1].tls = Some(BackendTlsConfig::default());
    let secrets = shard_urls(&["redis://redis-a", "redis://redis-b"]);
    let shards = shards_from_config(&config, &secrets).unwrap();
    assert_eq!(shards[0].transport(), Transport::Tls(ServerCheck::Verify));
    assert_eq!(shards[1].transport(), Transport::Plaintext);
}

#[test]
fn the_command_timeout_and_key_prefix_are_the_sections_on_every_shard() {
    let mut config = RedisConfig {
        command_timeout: ConfigDuration::from_secs(3),
        key_prefix: KeyPrefix::new("shared:").unwrap(),
        ..sharded_config(2)
    };
    config.endpoints[0].pool_size = Some(2);
    let secrets = shard_urls(&["redis://redis-a", "redis://redis-b"]);
    let shards = shards_from_config(&config, &secrets).unwrap();
    for shard in &shards {
        assert_eq!(shard.command_timeout, Duration::from_secs(3));
        assert_eq!(shard.key_prefix, KeyPrefix::new("shared:").unwrap());
    }
}

#[test]
fn a_sentinel_password_of_a_shard_is_read_from_that_shard_only() {
    let mut config = sharded_config(2);
    let mut sentinel = sentinel_of("master-0");
    sentinel.password = Some(SecretRef::Env("SENTINEL_PASSWORD_0".to_owned()));
    config.endpoints[0] = RedisEndpoint {
        mode: Some(RedisMode::Sentinel),
        sentinel: Some(sentinel),
        ..config.endpoints[0].clone()
    };
    let secrets = shard_urls(&["redis://redis-a", "redis://redis-b"]);
    let error = shards_from_config(&config, &secrets).unwrap_err();
    let SettingsError::ShardOwn { index: 0, fault } = &error else {
        panic!("expected shard 0 to be named, got {error:?}");
    };
    assert!(matches!(**fault, SettingsError::SentinelPassword(_)));
}

#[test]
fn the_plain_config_reader_refuses_several_endpoints() {
    let secrets = shard_urls(&["redis://redis-a", "redis://redis-b"]);
    assert_eq!(
        from_config(&sharded_config(2), &secrets).unwrap_err(),
        SettingsError::SeveralShards { count: 2 }
    );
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
        key_prefix: KeyPrefix::new("tenant-a:").unwrap(),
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
    assert_eq!(KeyPrefix::new(""), Err(KeyPrefixError::Empty));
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
        tls: BackendTlsConfig {
            enabled: true,
            ca_file: Some(PathBuf::from("/etc/ostrel/redis-ca.pem")),
            ..BackendTlsConfig::default()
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
    let tls = BackendTlsConfig {
        enabled: true,
        ca_file: Some(PathBuf::from("/etc/ostrel/redis-ca.pem")),
        client_cert: Some(BackendClientCertConfig {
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

#[test]
fn a_standalone_endpoint_is_its_host_and_port_without_its_credentials() {
    let settings = from_config(
        &standalone_config(),
        &redis_url("redis://ostrel:s3cret@redis-0:6380/2"),
    )
    .unwrap();

    assert_eq!(settings.endpoint(), "redis-0:6380");
}

#[test]
fn a_sentinel_endpoint_names_the_master_it_follows() {
    let settings = from_config(
        &sentinel_config(),
        &redis_url("redis://ostrel:s3cret@redis-0"),
    )
    .unwrap();

    assert!(
        settings.endpoint().starts_with("sentinel:"),
        "{}",
        settings.endpoint()
    );
    assert!(!settings.endpoint().contains("s3cret"));
}
