use ostrel_config::{ClientEntry, ClientSecretHash, ClientSecretMethod, ClusterConfig, RedisMode};

use super::*;
use crate::config_options::OptionsError;
use crate::redis::Server;

fn config() -> NodeConfig {
    NodeConfig {
        cluster_name: "e2e-test".to_owned(),
        ports: Ports {
            data: 17_001,
            control: 17_002,
            ops: 17_003,
        },
        timing: Timing::default(),
        control_issuer: "http://127.0.0.1:17004".to_owned(),
        control_jwks_uri: "http://127.0.0.1:17004/jwks".to_owned(),
        extra: Extra::default(),
    }
}

#[test]
fn the_rendered_config_holds_under_the_structural_rules_of_the_config_schema() {
    let loaded = ClusterConfig::from_yaml(&config().render()).expect("the rendered config parses");

    loaded.validate().expect("the rendered config holds");
}

#[test]
fn the_rendered_config_binds_the_ports_it_was_given() {
    let loaded = ClusterConfig::from_yaml(&config().render()).expect("the rendered config parses");

    assert_eq!(loaded.listeners[0].bind.to_string(), "127.0.0.1:17001");
    assert_eq!(loaded.control.bind.to_string(), "127.0.0.1:17002");
    assert_eq!(loaded.ops.bind.to_string(), "127.0.0.1:17003");
}

#[test]
fn the_rendered_config_carries_the_timing_it_was_given() {
    let timing = Timing {
        lease_ttl: Duration::from_millis(6_000),
        heartbeat_interval: Duration::from_millis(2_000),
        ..Timing::default()
    };

    let loaded = ClusterConfig::from_yaml(&NodeConfig { timing, ..config() }.render())
        .expect("the rendered config parses");

    assert_eq!(
        Duration::from(loaded.responders.lease_ttl),
        Duration::from_secs(6)
    );
    assert_eq!(
        Duration::from(loaded.responders.heartbeat_interval),
        Duration::from_secs(2)
    );
}

#[test]
fn the_default_timing_keeps_a_heartbeat_within_a_third_of_a_lease() {
    let Timing {
        heartbeat_interval,
        lease_ttl,
        ..
    } = Timing::default();

    assert!(heartbeat_interval * 3 <= lease_ttl, "{lease_ttl:?}");
}

#[test]
fn the_default_timing_puts_every_duration_a_stall_could_cross_out_of_reach_of_the_failure_bound() {
    let Timing {
        heartbeat_interval,
        lease_ttl,
        dispatch_grace,
        claim_grace,
        ..
    } = Timing::default();
    let out_of_reach = crate::wait::GRACE * 10;

    for (name, duration) in [
        ("heartbeat_interval", heartbeat_interval),
        ("lease_ttl", lease_ttl),
        ("dispatch_grace", dispatch_grace),
        ("claim_grace", claim_grace),
    ] {
        assert!(duration >= out_of_reach, "{name} is {duration:?}");
    }
}

#[test]
fn a_listener_exposes_the_labels_the_extra_names_and_its_default_label_otherwise() {
    let extra = Extra {
        listener_expose: vec!["elsewhere".to_owned(), "also".to_owned()],
        ..Extra::default()
    };

    let named = ClusterConfig::from_yaml(&NodeConfig { extra, ..config() }.render())
        .expect("the rendered config parses");
    let default = ClusterConfig::from_yaml(&config().render()).expect("the rendered config parses");

    assert_eq!(named.listeners[0].expose, ["elsewhere", "also"]);
    assert_eq!(default.listeners[0].expose, ["internal"]);
}

#[test]
fn a_listener_carries_the_streams_per_connection_the_extra_names_and_its_default_otherwise() {
    let extra = Extra {
        listener_max_concurrent_streams: Some(1),
        ..Extra::default()
    };

    let named = ClusterConfig::from_yaml(&NodeConfig { extra, ..config() }.render())
        .expect("the rendered config parses");
    let default = ClusterConfig::from_yaml(&config().render()).expect("the rendered config parses");

    assert_eq!(named.listeners[0].max_concurrent_streams_per_connection, 1);
    assert_eq!(
        default.listeners[0].max_concurrent_streams_per_connection,
        1000
    );
}

#[test]
fn a_listener_carries_the_connections_the_extra_names_and_its_default_otherwise() {
    let extra = Extra {
        listener_max_connections: Some(25_000),
        ..Extra::default()
    };

    let named = ClusterConfig::from_yaml(&NodeConfig { extra, ..config() }.render())
        .expect("the rendered config parses");
    let default = ClusterConfig::from_yaml(&config().render()).expect("the rendered config parses");

    assert_eq!(named.listeners[0].max_connections, 25_000);
    assert_eq!(default.listeners[0].max_connections, 10_000);
}

#[test]
fn a_listener_accepts_user_auth_unless_the_extra_says_it_does_not() {
    let extra = Extra {
        listener_accept_user_auth: Some(false),
        ..Extra::default()
    };

    let named = ClusterConfig::from_yaml(&NodeConfig { extra, ..config() }.render())
        .expect("the rendered config parses");
    let default = ClusterConfig::from_yaml(&config().render()).expect("the rendered config parses");

    assert!(!named.listeners[0].accept_user_auth);
    assert!(default.listeners[0].accept_user_auth);
}

#[test]
fn a_listener_carries_the_client_auth_the_extra_names() {
    let extra = Extra {
        listener_require_client_auth: Some(false),
        auth_lines: vec![
            "  user:\n    issuers:\n      - name: idp\n        issuer: https://idp.test\n        audiences: [ostrel-api]"
                .to_owned(),
        ],
        ..Extra::default()
    };

    let named = ClusterConfig::from_yaml(&NodeConfig { extra, ..config() }.render())
        .expect("the rendered config parses");
    let default = ClusterConfig::from_yaml(&config().render()).expect("the rendered config parses");

    assert!(!named.listeners[0].require_client_auth);
    assert!(default.listeners[0].require_client_auth);
}

#[test]
fn more_listeners_follow_the_first_and_keep_their_own_keys() {
    let extra = Extra {
        more_listeners: vec![
            "  - name: public\n    kind: grpc\n    bind: 127.0.0.1:0\n    expose: [public]"
                .to_owned(),
        ],
        ..Extra::default()
    };

    let config = ClusterConfig::from_yaml(&NodeConfig { extra, ..config() }.render())
        .expect("the rendered config parses");

    let names: Vec<&str> = config.listeners.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["internal", "public"]);
    assert_eq!(config.listeners[1].expose, ["public"]);
}

#[test]
fn extra_sections_are_appended_to_the_file() {
    let extra = Extra {
        auth_lines: vec!["# an auth line".to_owned()],
        sections: vec!["registry:\n  ownership: []".to_owned()],
        ..Extra::default()
    };

    let rendered = NodeConfig { extra, ..config() }.render();

    assert!(rendered.ends_with("# an auth line\nregistry:\n  ownership: []\n"));
}

#[test]
fn an_auth_line_stays_under_auth_whatever_defaults_the_options_give() {
    let extra = Extra {
        options: ConfigOptions {
            op_timeout: Some(Duration::from_secs(90)),
            ..ConfigOptions::default()
        },
        auth_lines: vec![
            "  user:\n    issuers:\n      - name: idp\n        issuer: https://idp.test\n        audiences: [ostrel-api]"
                .to_owned(),
        ],
        ..Extra::default()
    };

    let rendered = NodeConfig { extra, ..config() }.render();

    let parsed = ClusterConfig::from_yaml(&rendered);
    assert!(parsed.is_ok(), "{parsed:?}\n{rendered}");
}

#[test]
fn the_signing_keys_are_one_active_key() {
    let keys: serde_json::Value =
        serde_json::from_str(&signing_keys()).expect("the signing keys are JSON");

    assert_eq!(keys["keys"][0]["status"], "active");
    assert_eq!(keys["keys"].as_array().map(Vec::len), Some(1));
}

#[test]
fn the_default_config_is_the_text_every_cluster_started_with() {
    assert_eq!(config().render(), DEFAULT_RENDERING);
}

const DEFAULT_RENDERING: &str = "\
cluster:
  name: e2e-test
node:
  drain_timeout: 8000ms
  stream_drain_grace: 1000ms
  shutdown_grace: 1000ms
  ready_grace: 0ms
backend:
  kind: redis
  redis:
    url_env: OSTREL_E2E_REDIS_URL
    command_timeout: 600000ms
listeners:
  - name: internal
    kind: grpc
    bind: 127.0.0.1:17001
control:
  bind: 127.0.0.1:17002
  ui:
    enabled: false
ops:
  bind: 127.0.0.1:17003
responders:
  lease_ttl: 10800000ms
  heartbeat_interval: 300000ms
housekeeping:
  reaper_interval: 1000ms
  poll_interval: 250ms
  contracts_poll_interval: 1000ms
  dispatch_grace: 3600000ms
  claim_grace: 3600000ms
  sweep_interval: 1000ms
  invoke_keepalive_interval: 2000ms
auth:
  client:
    issuer: https://ostrel.e2e.invalid
    signing_keys_env: OSTREL_E2E_SIGNING_KEYS
    clients:
      - id: e2e-client
        methods:
          client_secret:
            hash: '$argon2id$v=19$m=19456,t=2,p=1$nXNwLb2jwrqTjKJlVYpJ5w$+8RxEdQP+ksp0TJQe+ZHyBnUtmb7etr8l+b4LNSbisY'
  control:
    issuers:
      - name: e2e
        issuer: http://127.0.0.1:17004
        jwks_uri: http://127.0.0.1:17004/jwks
        audiences: [ostrel-control]
        attributes:
          subject: claims.sub
    roles:
      admin: 'true'
  authz:
    default_call: 'true'
    default_serve: 'true'
";

#[test]
fn the_rendered_config_carries_the_redis_command_timeout_the_extra_names_and_one_no_delay_reaches_otherwise()
 {
    let none = ClusterConfig::from_yaml(&config().render()).expect("the rendered config parses");
    let extra = Extra {
        redis_command_timeout: Some(Duration::from_secs(300)),
        ..Extra::default()
    };
    let set = ClusterConfig::from_yaml(&NodeConfig { extra, ..config() }.render())
        .expect("the rendered config parses");

    assert_eq!(
        Duration::from(
            set.backend
                .redis
                .expect("redis is configured")
                .command_timeout
        ),
        Duration::from_secs(300)
    );
    assert_eq!(
        Duration::from(
            none.backend
                .redis
                .expect("redis is configured")
                .command_timeout
        ),
        Duration::from_secs(600)
    );
}

#[test]
fn the_rendered_config_serialises_and_parses_back_to_the_same_config_but_for_its_inline_hashes() {
    let loaded = ClusterConfig::from_yaml(&config().render()).expect("the rendered config parses");

    let written = serde_json::to_string(&loaded).expect("the config serialises");
    let mut reread = ClusterConfig::from_yaml(&written).expect("the serialised config parses");

    let shown = clients_of(&mut reread);
    let given = clients_of_loaded(&loaded);
    assert_eq!(shown.len(), given.len());
    for (shown, given) in shown.iter_mut().zip(given) {
        let Some(ClientSecretMethod {
            hash: ClientSecretHash::Inline(digest),
        }) = &shown.methods.client_secret
        else {
            panic!("the template's client has an inline hash: {shown:?}");
        };
        assert!(digest.starts_with("inline:sha256:"), "{digest}");
        shown
            .methods
            .client_secret
            .clone_from(&given.methods.client_secret);
    }
    assert_eq!(reread, loaded);
}

fn clients_of(config: &mut ClusterConfig) -> &mut Vec<ClientEntry> {
    &mut config
        .auth
        .client
        .as_mut()
        .expect("the template has client auth")
        .clients
}

fn clients_of_loaded(config: &ClusterConfig) -> &[ClientEntry] {
    &config
        .auth
        .client
        .as_ref()
        .expect("the template has client auth")
        .clients
}

#[test]
fn the_rendered_config_names_the_sentinels_and_the_master_the_extra_names_and_is_standalone_otherwise()
 {
    let none = ClusterConfig::from_yaml(&config().render()).expect("the rendered config parses");
    let extra = Extra {
        redis_sentinels: Some(RedisSentinels {
            master_name: "ostrel-e2e".to_owned(),
            nodes: vec!["172.17.0.4:26379".to_owned(), "172.17.0.5:26379".to_owned()],
        }),
        ..Extra::default()
    };
    let set = ClusterConfig::from_yaml(&NodeConfig { extra, ..config() }.render())
        .expect("the rendered config parses");

    let none = none.backend.redis.expect("redis is configured");
    let set = set.backend.redis.expect("redis is configured");
    assert_eq!((none.mode, none.sentinel), (RedisMode::Standalone, None));
    assert_eq!(set.mode, RedisMode::Sentinel);
    let sentinel = set.sentinel.expect("the sentinel section is rendered");
    assert_eq!(sentinel.master_name, "ostrel-e2e");
    assert_eq!(
        sentinel
            .nodes
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["172.17.0.4:26379", "172.17.0.5:26379"]
    );
}

#[test]
fn the_rendered_config_carries_the_redis_pool_size_the_extra_names_and_the_nodes_own_otherwise() {
    let none = ClusterConfig::from_yaml(&config().render()).expect("the rendered config parses");
    let extra = Extra {
        redis_pool_size: Some(1),
        ..Extra::default()
    };
    let set = ClusterConfig::from_yaml(&NodeConfig { extra, ..config() }.render())
        .expect("the rendered config parses");

    assert_eq!(set.backend.redis.expect("redis is configured").pool_size, 1);
    assert_eq!(
        none.backend.redis.expect("redis is configured").pool_size,
        4
    );
}

#[test]
fn the_control_port_trusts_the_clients_tokens_where_the_extra_says_and_only_the_control_issuer_otherwise()
 {
    let extra = Extra {
        control_trusts_clients: true,
        ..Extra::default()
    };

    let trusting = ClusterConfig::from_yaml(&NodeConfig { extra, ..config() }.render())
        .expect("the rendered config parses");
    trusting.validate().expect("the rendered config holds");
    let default = ClusterConfig::from_yaml(&config().render()).expect("the rendered config parses");

    let issuers = |loaded: &ClusterConfig| {
        loaded
            .auth
            .control
            .as_ref()
            .expect("a control section")
            .issuers
            .iter()
            .map(|issuer| {
                (
                    issuer.name.clone(),
                    issuer.jwks_uri.clone(),
                    issuer.audiences.clone(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(issuers(&default).len(), 1);
    assert_eq!(
        issuers(&trusting).get(1),
        Some(&(
            "clients".to_owned(),
            Some("http://127.0.0.1:17004/jwks".to_owned()),
            vec!["e2e-test".to_owned()]
        ))
    );
}

fn postgres_config(section: PostgresSection) -> ClusterConfig {
    let rendered = NodeConfig {
        extra: Extra {
            backend: BackendChoice::Postgres(section),
            ..Extra::default()
        },
        ..config()
    }
    .render();
    let loaded = ClusterConfig::from_yaml(&rendered).expect("the rendered config parses");
    loaded.validate().expect("the rendered config holds");
    loaded
}

#[test]
fn a_postgres_backend_renders_its_schema_and_listens_for_notices_unless_told_not_to() {
    let loaded = postgres_config(PostgresSection::in_schema("e2e_one"));

    let postgres = loaded.backend.postgres.expect("the section is there");
    assert_eq!(loaded.backend.kind, ostrel_config::BackendKind::Postgres);
    assert!(loaded.backend.redis.is_none());
    assert_eq!(postgres.schema, "e2e_one");
    assert!(postgres.notifications.enabled);
    assert_eq!(postgres.notifications.url, None);
    assert_eq!(postgres.notifications.connections(), 1);
    assert_eq!(
        Duration::from(postgres.command_timeout),
        REDIS_COMMAND_TIMEOUT_NO_DELAY_REACHES
    );
}

#[test]
fn a_postgres_backend_without_notifications_renders_them_off() {
    let loaded = postgres_config(PostgresSection {
        notifications: false,
        ..PostgresSection::in_schema("e2e_two")
    });

    let postgres = loaded.backend.postgres.expect("the section is there");
    assert!(!postgres.notifications.enabled);
}

#[test]
fn a_postgres_backend_names_the_listen_url_the_connections_the_pool_and_the_timeout_the_section_gives()
 {
    let loaded = postgres_config(PostgresSection {
        listen_url: Some("postgres://direct".to_owned()),
        listen_connections: Some(4),
        pool_size: Some(9),
        command_timeout: Some(Duration::from_secs(3)),
        ..PostgresSection::in_schema("e2e_three")
    });

    let postgres = loaded.backend.postgres.expect("the section is there");
    assert_eq!(
        postgres.notifications.url,
        Some(ostrel_config::SecretRef::Env(
            POSTGRES_LISTEN_URL_VAR.to_owned()
        ))
    );
    assert_eq!(postgres.notifications.connections(), 4);
    assert_eq!(postgres.pool_size, 9);
    assert_eq!(
        Duration::from(postgres.command_timeout),
        Duration::from_secs(3)
    );
}

#[test]
fn the_environment_of_a_redis_backend_is_its_url_and_of_a_postgres_backend_its_urls() {
    assert_eq!(
        BackendChoice::Redis.environment("redis://r"),
        [(REDIS_URL_VAR, "redis://r".to_owned())]
    );
    let direct = BackendChoice::Postgres(PostgresSection::in_schema("e2e_four"));
    assert_eq!(
        direct.environment("postgres://p"),
        [(POSTGRES_URL_VAR, "postgres://p".to_owned())]
    );
    let split = BackendChoice::Postgres(PostgresSection {
        listen_url: Some("postgres://l".to_owned()),
        ..PostgresSection::in_schema("e2e_five")
    });
    assert_eq!(
        split.environment("postgres://p"),
        [
            (POSTGRES_URL_VAR, "postgres://p".to_owned()),
            (POSTGRES_LISTEN_URL_VAR, "postgres://l".to_owned()),
        ]
    );
}

fn on_postgres(extra: Extra) -> Extra {
    Extra {
        backend: BackendChoice::Postgres(PostgresSection::in_schema("e2e_test")),
        ..extra
    }
}

#[test]
fn a_setting_of_a_cluster_on_redis_is_refused_on_a_cluster_on_postgres_naming_it() {
    let settings = [
        (
            "redis_command_timeout",
            Extra {
                redis_command_timeout: Some(Duration::from_secs(3)),
                ..Extra::default()
            },
        ),
        (
            "redis_relay",
            Extra {
                redis_relay: true,
                ..Extra::default()
            },
        ),
        (
            "redis_pool_size",
            Extra {
                redis_pool_size: Some(2),
                ..Extra::default()
            },
        ),
        (
            "redis_sentinels",
            Extra {
                redis_sentinels: Some(RedisSentinels {
                    master_name: "primary".to_owned(),
                    nodes: vec!["sentinel:26379".to_owned()],
                }),
                ..Extra::default()
            },
        ),
    ];

    for (setting, extra) in settings {
        let refused = on_postgres(extra).validate_backend(Server::Redis);

        assert_eq!(
            refused,
            Err(OptionsError::RedisSettingOnPostgres { setting }),
            "{setting}"
        );
    }
}

#[test]
fn a_latency_on_the_link_to_the_backend_is_a_setting_of_either_backend() {
    let slow = Extra {
        backend_latency: Some(Duration::from_millis(5)),
        ..Extra::default()
    };

    assert_eq!(
        on_postgres(slow.clone()).validate_backend(Server::Redis),
        Ok(())
    );
    assert_eq!(slow.validate_backend(Server::Redis), Ok(()));
}

#[test]
fn a_redis_server_other_than_the_default_is_refused_on_a_cluster_on_postgres() {
    let refused = on_postgres(Extra::default()).validate_backend(Server::Valkey);

    assert_eq!(
        refused,
        Err(OptionsError::RedisSettingOnPostgres { setting: "server" })
    );
}

#[test]
fn a_cluster_on_postgres_that_sets_nothing_of_redis_is_accepted_and_a_cluster_on_redis_keeps_its_settings()
 {
    assert_eq!(
        on_postgres(Extra::default()).validate_backend(Server::Redis),
        Ok(())
    );
    let on_redis = Extra {
        redis_relay: true,
        redis_pool_size: Some(2),
        ..Extra::default()
    };
    assert_eq!(on_redis.validate_backend(Server::Valkey), Ok(()));
}

#[test]
fn the_rendered_config_of_a_cluster_on_one_redis_names_the_one_url_and_no_shard_list() {
    let loaded = ClusterConfig::from_yaml(&config().render()).expect("the rendered config parses");

    let redis = loaded.backend.redis.expect("redis is configured");
    assert_eq!(
        redis.endpoints,
        [ostrel_config::SecretRef::Env(REDIS_URL_VAR.to_owned())]
    );
}

#[test]
fn the_rendered_config_lists_one_shard_per_url_the_extra_names_after_the_first() {
    let extra = Extra {
        redis_more_shards: vec!["redis://second".to_owned(), "redis://third".to_owned()],
        ..Extra::default()
    };
    let loaded = ClusterConfig::from_yaml(&NodeConfig { extra, ..config() }.render())
        .expect("the rendered config parses");

    let redis = loaded.backend.redis.expect("redis is configured");
    assert_eq!(
        redis.endpoints,
        [
            ostrel_config::SecretRef::Env(REDIS_URL_VAR.to_owned()),
            ostrel_config::SecretRef::Env("OSTREL_E2E_REDIS_URL_1".to_owned()),
            ostrel_config::SecretRef::Env("OSTREL_E2E_REDIS_URL_2".to_owned()),
        ]
    );
}

#[test]
fn the_environment_of_the_shards_after_the_first_is_one_variable_per_url_in_order() {
    let extra = Extra {
        redis_more_shards: vec!["redis://second".to_owned(), "redis://third".to_owned()],
        ..Extra::default()
    };

    assert_eq!(
        extra.more_shards_environment(),
        [
            (
                "OSTREL_E2E_REDIS_URL_1".to_owned(),
                "redis://second".to_owned()
            ),
            (
                "OSTREL_E2E_REDIS_URL_2".to_owned(),
                "redis://third".to_owned()
            ),
        ]
    );
    assert_eq!(Extra::default().more_shards_environment(), []);
}

#[test]
fn shards_beside_a_postgres_backend_are_refused_naming_the_setting() {
    let refused = on_postgres(Extra {
        redis_more_shards: vec!["redis://second".to_owned()],
        ..Extra::default()
    })
    .validate_backend(Server::Redis);

    assert_eq!(
        refused,
        Err(OptionsError::RedisSettingOnPostgres {
            setting: "redis_more_shards"
        })
    );
}

#[test]
fn the_rendered_config_carries_the_local_group_weight_the_extra_names_and_none_otherwise() {
    let none = ClusterConfig::from_yaml(&config().render()).expect("the rendered config parses");
    let extra = Extra {
        local_group_weight: Some(1000),
        ..Extra::default()
    };
    let set = ClusterConfig::from_yaml(&NodeConfig { extra, ..config() }.render())
        .expect("the rendered config parses");

    assert_eq!(
        (
            none.housekeeping.local_group_weight,
            set.housekeeping.local_group_weight
        ),
        (0, 1000)
    );
}
