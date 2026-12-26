use std::num::NonZeroU32;
use std::time::Duration;

use ostrel_backend::types::Retention;
use ostrel_config::{BackendTlsConfig, ClusterConfig, SecretResolutionError};
use tokio_postgres::config::SslMode;

use super::*;
use crate::test_support::{FakeSecrets, TestPki};

const URL_VARIABLE: &str = "OSTREL_POSTGRES_URL";
const LISTEN_URL_VARIABLE: &str = "OSTREL_POSTGRES_LISTEN_URL";
const PLAIN_URL: &str = "postgres://ostrel:s3cret-pw@db.example:5432/app";

fn cluster(backend: &str) -> ClusterConfig {
    ClusterConfig::from_yaml(&format!(
        "cluster:\n  name: test\n{backend}listeners:\n  - name: internal\n    kind: grpc\n    bind: 0.0.0.0:7700\n"
    ))
    .expect("the file parses")
}

fn postgres_block(keys: &str) -> String {
    let mut block =
        format!("backend:\n  kind: postgres\n  postgres:\n    url_env: {URL_VARIABLE}\n");
    for line in keys.lines() {
        block.push_str("    ");
        block.push_str(line);
        block.push('\n');
    }
    block
}

fn read(keys: &str, secrets: &FakeSecrets) -> Result<PostgresSettings, SettingsError> {
    let config = cluster(&postgres_block(keys));
    secrets.as_source(|source| PostgresSettings::from_config(&config, source))
}

fn at(url: &str) -> FakeSecrets {
    FakeSecrets::default().with_env(URL_VARIABLE, url)
}

fn settings(url: &str) -> PostgresSettings {
    read("", &at(url)).expect("the settings read")
}

fn refused(url: &str) -> SettingsError {
    read("", &at(url)).expect_err("the settings are refused")
}

#[test]
fn a_config_that_sets_every_key_is_read_whole() {
    let pki = TestPki::new();
    let secrets = at("postgres://ostrel:s3cret-pw@db.example:5433/app?sslmode=verify-full")
        .with_env(
            LISTEN_URL_VARIABLE,
            "postgres://ostrel:s3cret-pw@direct.example:5432/app",
        )
        .with_file("/etc/ostrel/postgres-ca.pem", pki.ca_pem());
    let keys = format!(
        "schema: tenant_a\npool_size: 7\ncommand_timeout: 3s\ntls:\n  enabled: true\n  ca_file: /etc/ostrel/postgres-ca.pem\nnotifications:\n  enabled: true\n  url_env: {LISTEN_URL_VARIABLE}\n  connections: 3\n"
    );

    let settings = read(&keys, &secrets).expect("the settings read");

    assert_eq!(settings.schema.as_str(), "tenant_a");
    assert_eq!(settings.pool_size, NonZeroU32::new(7).unwrap());
    assert_eq!(settings.command_timeout, Duration::from_secs(3));
    assert_eq!(settings.target.config.get_ports(), &[5433]);
    assert!(settings.target.tls.is_some());
    assert!(settings.notifications.enabled);
    assert_eq!(
        settings.notifications.connections,
        NonZeroU32::new(3).unwrap()
    );
    let listen = settings
        .notifications
        .listen
        .expect("a direct listen target");
    assert_eq!(listen.config.get_ports(), &[5432]);
    assert!(
        listen.tls.is_some(),
        "the TLS settings cover the listen connections too"
    );
}

#[test]
fn a_config_that_sets_only_the_url_gets_the_defaults() {
    let settings = settings(PLAIN_URL);

    assert_eq!(settings.schema.as_str(), "ostrel");
    assert_eq!(settings.pool_size, NonZeroU32::new(16).unwrap());
    assert_eq!(settings.command_timeout, Duration::from_secs(2));
    assert!(settings.notifications.enabled);
    assert_eq!(settings.notifications.connections, NonZeroU32::MIN);
    assert!(settings.notifications.listen.is_none());
    assert!(settings.target.tls.is_none());
    assert_eq!(settings.retention, Retention::default());
}

#[test]
fn notifications_can_be_switched_off() {
    let settings = read("notifications:\n  enabled: false\n", &at(PLAIN_URL)).unwrap();

    assert!(!settings.notifications.enabled);
    assert!(settings.notifications.listen.is_none());
}

#[test]
fn settings_can_ask_for_several_listen_connections() {
    let settings = settings(PLAIN_URL)
        .with_listen_connections(NonZeroU32::new(3).unwrap())
        .unwrap();

    assert_eq!(settings.notifications.connections.get(), 3);
    assert!(settings.notifications.enabled);
}

#[test]
fn a_zero_pool_size_is_refused() {
    let error = read("pool_size: 0\n", &at(PLAIN_URL)).unwrap_err();

    assert_eq!(error, SettingsError::ZeroPoolSize);
    assert_eq!(
        error.to_string(),
        "backend.postgres.pool_size must be at least 1"
    );
}

#[test]
fn a_zero_command_timeout_is_refused() {
    let error = read("command_timeout: 0s\n", &at(PLAIN_URL)).unwrap_err();

    assert_eq!(error, SettingsError::ZeroCommandTimeout);
    assert_eq!(
        error.to_string(),
        "backend.postgres.command_timeout must be positive"
    );
}

#[test]
fn zero_listen_connections_are_refused() {
    let error = read("notifications:\n  connections: 0\n", &at(PLAIN_URL)).unwrap_err();

    assert_eq!(error, SettingsError::ZeroListenConnections);
    assert_eq!(
        error.to_string(),
        "backend.postgres.notifications.connections must be at least 1"
    );
}

#[test]
fn more_listen_connections_than_postgres_channels_are_refused() {
    let error = read("notifications:\n  connections: 17\n", &at(PLAIN_URL))
        .expect_err("seventeen listen connections are refused");

    assert_eq!(
        error.to_string(),
        "backend.postgres.notifications.connections must be at most 16, the number of Postgres channels a deployment listens on"
    );
}

#[test]
fn the_builder_refuses_more_listen_connections_than_postgres_channels_and_takes_as_many() {
    let refused = settings(PLAIN_URL)
        .with_listen_connections(NonZeroU32::new(17).unwrap())
        .unwrap_err();
    let taken = settings(PLAIN_URL)
        .with_listen_connections(NonZeroU32::new(16).unwrap())
        .unwrap();

    assert_eq!(
        refused,
        SettingsError::TooManyListenConnections { most: 16 }
    );
    assert_eq!(taken.notifications.connections.get(), 16);
}

#[test]
fn the_most_listen_connections_the_config_allows_are_the_postgres_channels_a_deployment_has() {
    assert_eq!(
        MAX_POSTGRES_LISTEN_CONNECTIONS,
        crate::notices::NOTICE_CHANNELS
    );
}

#[test]
fn as_many_listen_connections_as_postgres_channels_are_read() {
    let settings = read("notifications:\n  connections: 16\n", &at(PLAIN_URL)).unwrap();

    assert_eq!(settings.notifications.connections.get(), 16);
}

#[test]
fn a_config_without_a_postgres_section_is_refused() {
    let config = cluster("backend:\n  kind: memory\n");

    let error = FakeSecrets::default()
        .as_source(|source| PostgresSettings::from_config(&config, source))
        .unwrap_err();

    assert_eq!(error, SettingsError::SectionMissing);
    assert_eq!(error.to_string(), "backend.postgres is not set");
}

#[test]
fn an_unset_url_variable_is_reported() {
    let error = read("", &FakeSecrets::default()).unwrap_err();

    assert_eq!(
        error,
        SettingsError::Url(SecretResolutionError::EnvVarNotSet {
            var: URL_VARIABLE.to_owned()
        })
    );
}

#[test]
fn an_unset_listen_url_variable_is_reported() {
    let keys = format!("notifications:\n  url_env: {LISTEN_URL_VARIABLE}\n");

    let error = read(&keys, &at(PLAIN_URL)).unwrap_err();

    assert_eq!(
        error,
        SettingsError::ListenUrl(SecretResolutionError::EnvVarNotSet {
            var: LISTEN_URL_VARIABLE.to_owned()
        })
    );
}

#[test]
fn a_url_that_is_not_a_postgres_url_is_refused() {
    for url in [
        "mysql://db.example/app",
        "host=db.example user=ostrel sslmode=require",
        "db.example",
    ] {
        let error = refused(url);

        assert_eq!(error, SettingsError::UnsupportedUrlScheme, "{url}");
    }
    assert_eq!(
        SettingsError::UnsupportedUrlScheme.to_string(),
        "backend.postgres.url must be a postgres:// or postgresql:// URL"
    );
}

#[test]
fn a_postgresql_scheme_is_a_postgres_url() {
    let settings = settings("postgresql://ostrel@db.example/app");

    assert_eq!(settings.target.config.get_dbname(), Some("app"));
}

#[test]
fn a_url_the_driver_cannot_parse_is_refused_without_quoting_it() {
    let error = refused("postgres://ostrel:s3cret-pw@db.example:notaport/app");

    assert!(
        matches!(error, SettingsError::InvalidUrl { .. }),
        "{error:?}"
    );
    assert!(!error.to_string().contains("s3cret-pw"), "{error}");
    assert!(!format!("{error:?}").contains("s3cret-pw"), "{error:?}");
}

#[test]
fn a_url_names_its_hosts_for_a_failover() {
    let settings = settings(
        "postgres://ostrel@one.example:5432,two.example:5433/app?target_session_attrs=read-write",
    );

    assert_eq!(settings.target.config.get_hosts().len(), 2);
    assert_eq!(settings.target.config.get_ports(), &[5432, 5433]);
}

#[test]
fn no_sslmode_is_plain() {
    let settings = settings(PLAIN_URL);

    assert!(settings.target.tls.is_none());
    assert_eq!(settings.target.config.get_ssl_mode(), SslMode::Disable);
}

#[test]
fn sslmode_disable_is_plain() {
    let settings = settings("postgres://ostrel@db.example/app?sslmode=disable");

    assert!(settings.target.tls.is_none());
    assert_eq!(settings.target.config.get_ssl_mode(), SslMode::Disable);
}

#[test]
fn require_verify_ca_and_verify_full_ask_for_tls() {
    for mode in ["require", "verify-ca", "verify-full"] {
        let settings = settings(&format!("postgres://ostrel@db.example/app?sslmode={mode}"));

        assert!(settings.target.tls.is_some(), "{mode}");
        assert_eq!(
            settings.target.config.get_ssl_mode(),
            SslMode::Require,
            "{mode}"
        );
    }
}

#[test]
fn sslmode_among_other_parameters_asks_for_tls_and_leaves_the_rest() {
    let settings = settings(
        "postgres://ostrel@db.example/app?connect_timeout=5&sslmode=verify-full&target_session_attrs=read-write",
    );

    assert!(settings.target.tls.is_some());
    assert_eq!(
        settings.target.config.get_target_session_attrs(),
        tokio_postgres::config::TargetSessionAttrs::ReadWrite
    );
    assert_eq!(
        settings.target.config.get_connect_timeout(),
        Some(&Duration::from_secs(2)),
        "the command timeout bounds the connect, overriding the URL's connect_timeout"
    );
}

#[test]
fn a_connection_is_kept_alive_so_that_a_peer_that_vanished_is_noticed_within_a_minute() {
    let config = settings(PLAIN_URL).target.config;

    assert!(config.get_keepalives());
    assert_eq!(config.get_keepalives_idle(), Duration::from_secs(30));
    assert_eq!(
        config.get_keepalives_interval(),
        Some(Duration::from_secs(10))
    );
    assert_eq!(config.get_keepalives_retries(), Some(3));
}

#[test]
fn unacknowledged_data_ends_a_connection_after_four_command_timeouts_but_never_under_ten_seconds() {
    for (command_timeout, user_timeout) in [
        ("100ms", Duration::from_secs(10)),
        ("2s", Duration::from_secs(10)),
        ("3s", Duration::from_secs(12)),
        ("5s", Duration::from_secs(20)),
    ] {
        let config = read(
            &format!("command_timeout: {command_timeout}"),
            &at(PLAIN_URL),
        )
        .expect("the settings read")
        .target
        .config;

        assert_eq!(
            config.get_tcp_user_timeout(),
            Some(&user_timeout),
            "{command_timeout}"
        );
    }
}

#[test]
fn a_keepalive_or_user_timeout_the_url_sets_is_kept() {
    let config = settings(
        "postgres://ostrel@db.example/app?keepalives_idle=7&keepalives_interval=2&keepalives_retries=9&tcp_user_timeout=3000",
    )
    .target
    .config;

    assert_eq!(config.get_keepalives_idle(), Duration::from_secs(7));
    assert_eq!(
        config.get_keepalives_interval(),
        Some(Duration::from_secs(2))
    );
    assert_eq!(config.get_keepalives_retries(), Some(9));
    assert_eq!(config.get_tcp_user_timeout(), Some(&Duration::from_secs(3)));
}

#[test]
fn prefer_and_allow_are_refused_so_that_a_refused_handshake_never_falls_back_to_plaintext() {
    for mode in ["prefer", "allow"] {
        let error = refused(&format!("postgres://ostrel@db.example/app?sslmode={mode}"));

        assert_eq!(
            error,
            SettingsError::SslModeRefused {
                mode: mode.to_owned()
            }
        );
        assert_eq!(
            error.to_string(),
            format!(
                "backend.postgres.url asks for sslmode={mode}, which can fall back to plaintext; use disable, require, verify-ca or verify-full, or set backend.postgres.tls.enabled"
            )
        );
    }
}

#[test]
fn an_sslmode_that_is_not_one_is_refused() {
    let error = refused("postgres://ostrel@db.example/app?sslmode=sometimes");

    assert_eq!(
        error,
        SettingsError::SslModeRefused {
            mode: "sometimes".to_owned()
        }
    );
}

#[test]
fn enabled_tls_makes_prefer_and_allow_acceptable_because_tls_is_forced() {
    for mode in ["prefer", "allow"] {
        let secrets = at(&format!("postgres://ostrel@db.example/app?sslmode={mode}"));

        let settings = read("tls:\n  enabled: true\n", &secrets).unwrap();

        assert!(settings.target.tls.is_some(), "{mode}");
        assert_eq!(
            settings.target.config.get_ssl_mode(),
            SslMode::Require,
            "{mode}"
        );
    }
}

#[test]
fn enabled_tls_does_not_make_an_sslmode_that_is_not_one_acceptable() {
    let secrets = at("postgres://ostrel@db.example/app?sslmode=sometimes");

    let error = read("tls:\n  enabled: true\n", &secrets).unwrap_err();

    assert_eq!(
        error,
        SettingsError::SslModeRefused {
            mode: "sometimes".to_owned()
        }
    );
}

#[test]
fn enabled_tls_with_no_sslmode_is_tls() {
    let settings = read("tls:\n  enabled: true\n", &at(PLAIN_URL)).unwrap();

    assert!(settings.target.tls.is_some());
    assert_eq!(settings.target.config.get_ssl_mode(), SslMode::Require);
}

#[test]
fn enabled_tls_contradicting_sslmode_disable_is_refused() {
    let secrets = at("postgres://ostrel@db.example/app?sslmode=disable");

    let error = read("tls:\n  enabled: true\n", &secrets).unwrap_err();

    assert_eq!(error, SettingsError::SslModeDisablesTls);
    assert_eq!(
        error.to_string(),
        "backend.postgres.url asks for sslmode=disable while backend.postgres.tls.enabled is set"
    );
}

#[test]
fn a_verifying_sslmode_contradicting_insecure_skip_verify_is_refused() {
    for mode in ["verify-ca", "verify-full"] {
        let secrets = at(&format!("postgres://ostrel@db.example/app?sslmode={mode}"));

        let error = read(
            "tls:\n  enabled: true\n  insecure_skip_verify: true\n",
            &secrets,
        )
        .unwrap_err();

        assert_eq!(
            error,
            SettingsError::SslModeContradictsSkipVerify {
                mode: mode.to_owned()
            },
            "{mode}"
        );
        assert_eq!(
            error.to_string(),
            format!(
                "backend.postgres.url asks for sslmode={mode}, which verifies the server certificate, while backend.postgres.tls.insecure_skip_verify is set"
            )
        );
    }
}

#[test]
fn a_listen_url_with_a_verifying_sslmode_contradicting_insecure_skip_verify_is_refused() {
    for mode in ["verify-ca", "verify-full"] {
        let secrets = at(PLAIN_URL).with_env(
            LISTEN_URL_VARIABLE,
            &format!("postgres://ostrel@direct.example/app?sslmode={mode}"),
        );
        let keys = format!(
            "tls:\n  enabled: true\n  insecure_skip_verify: true\nnotifications:\n  url_env: {LISTEN_URL_VARIABLE}\n"
        );

        let error = read(&keys, &secrets).unwrap_err();

        assert_eq!(
            error,
            SettingsError::ListenSslModeContradictsSkipVerify {
                mode: mode.to_owned()
            },
            "{mode}"
        );
        assert!(
            error.to_string().starts_with(&format!(
                "backend.postgres.notifications.url asks for sslmode={mode}"
            )),
            "{error}"
        );
    }
}

#[test]
fn sslmode_require_beside_insecure_skip_verify_is_accepted_as_require_asks_no_verification() {
    let secrets = at("postgres://ostrel@db.example/app?sslmode=require");

    let settings = read(
        "tls:\n  enabled: true\n  insecure_skip_verify: true\n",
        &secrets,
    )
    .unwrap();

    assert!(settings.target.tls.is_some());
    assert_eq!(settings.target.config.get_ssl_mode(), SslMode::Require);
}

#[test]
fn tls_over_a_unix_socket_is_refused() {
    let error = refused("postgres://ostrel@%2Fvar%2Frun%2Fpostgresql/app?sslmode=require");

    assert_eq!(error, SettingsError::TlsOverUnixSocket);
    assert_eq!(
        error.to_string(),
        "TLS cannot secure the Unix socket that backend.postgres.url names"
    );
}

#[test]
fn the_listen_url_decides_on_tls_for_itself() {
    let secrets = at(PLAIN_URL).with_env(
        LISTEN_URL_VARIABLE,
        "postgres://ostrel@direct.example/app?sslmode=require",
    );
    let keys = format!("notifications:\n  url_env: {LISTEN_URL_VARIABLE}\n");

    let settings = read(&keys, &secrets).unwrap();

    assert!(settings.target.tls.is_none());
    let listen = settings.notifications.listen.unwrap();
    assert!(listen.tls.is_some());
    assert_eq!(listen.config.get_ssl_mode(), SslMode::Require);
}

#[test]
fn a_listen_url_with_sslmode_prefer_is_refused_naming_the_listen_url() {
    let secrets = at(PLAIN_URL).with_env(
        LISTEN_URL_VARIABLE,
        "postgres://ostrel@direct.example/app?sslmode=prefer",
    );
    let keys = format!("notifications:\n  url_env: {LISTEN_URL_VARIABLE}\n");

    let error = read(&keys, &secrets).unwrap_err();

    assert_eq!(
        error,
        SettingsError::ListenSslModeRefused {
            mode: "prefer".to_owned()
        }
    );
    assert!(
        error
            .to_string()
            .starts_with("backend.postgres.notifications.url asks for sslmode=prefer"),
        "{error}"
    );
}

#[test]
fn the_retention_the_backend_keeps_can_be_set() {
    let retention = Retention {
        revisions: NonZeroU32::new(3).unwrap(),
        ..Retention::default()
    };

    let settings = settings(PLAIN_URL).with_retention(retention);

    assert_eq!(settings.retention, retention);
}

#[test]
fn settings_never_show_the_password_of_a_url() {
    let secrets = at(PLAIN_URL).with_env(
        LISTEN_URL_VARIABLE,
        "postgres://ostrel:listen-pw@direct.example/app",
    );
    let keys = format!("notifications:\n  url_env: {LISTEN_URL_VARIABLE}\n");

    let shown = format!("{:?}", read(&keys, &secrets).unwrap());

    assert!(!shown.contains("s3cret-pw"), "{shown}");
    assert!(!shown.contains("listen-pw"), "{shown}");
    assert!(shown.contains("db.example"), "{shown}");
}

#[test]
fn the_postgres_section_alone_is_read_as_the_section_of_a_config_is() {
    let config = cluster(&postgres_block("schema: tenant_a\npool_size: 7\n"));
    let section = config
        .backend
        .postgres
        .as_ref()
        .expect("the section is set");

    let settings = at(PLAIN_URL)
        .as_source(|source| PostgresSettings::from_section(section, source))
        .expect("the section reads");

    assert_eq!(settings.schema().as_str(), "tenant_a");
    assert_eq!(settings.pool_size.get(), 7);
}

const SECURED_URL: &str = "postgres://ostrel:s3cret-pw@db.example:5432/app?sslmode=require";
const PLAIN_LISTEN_URL: &str = "postgres://ostrel:s3cret-pw@direct.example:5432/app";

fn unverified() -> PostgresTls {
    let config = BackendTlsConfig {
        enabled: true,
        insecure_skip_verify: true,
        ..BackendTlsConfig::default()
    };
    FakeSecrets::default()
        .as_source(|source| PostgresTls::from_config(&config, source))
        .expect("the tls reads")
        .expect("tls is enabled")
}

#[test]
fn the_listen_target_is_warned_of_when_the_commands_are_secured_and_it_is_not() {
    let settings = settings(SECURED_URL)
        .with_listen_url(PLAIN_LISTEN_URL, None)
        .unwrap();

    assert_eq!(
        settings.warning(),
        Some(
            "Postgres listen connections are not encrypted; add sslmode=require to backend.postgres.notifications.url, or enable backend.postgres.tls"
        )
    );
}

/// The plain-identifier rule lives in `ostrel-config`'s check and in [`SchemaName::new`]; this holds the two
/// to one verdict across the rule's edges, so neither can drift without the other.
#[test]
fn the_schema_name_rule_of_config_check_is_the_adapters_rule() {
    let longest = "a".repeat(63);
    let too_long = "a".repeat(64);
    let names = [
        "ostrel",
        "_a",
        "a1_",
        "tenant_a",
        "pgx",
        longest.as_str(),
        "",
        "A",
        "1a",
        "a-b",
        "a.b",
        "pg_x",
        "päx",
        too_long.as_str(),
    ];
    for name in names {
        let config = cluster(&postgres_block(&format!("schema: \"{name}\"")));
        let refused_by_config = config.validate().is_err_and(|violations| {
            violations
                .violations()
                .iter()
                .any(|violation| violation.key() == "backend.postgres.schema")
        });

        assert_eq!(
            SchemaName::new(name).is_err(),
            refused_by_config,
            "{name:?}: config check and the adapter must agree"
        );
    }
}

#[test]
fn the_migration_warning_is_that_of_the_commands_alone() {
    let secured = settings(SECURED_URL)
        .with_listen_url(PLAIN_LISTEN_URL, None)
        .unwrap();

    assert_eq!(
        secured.migration_warning(),
        None,
        "a migration opens no listen connection, so the plaintext listen URL is not its warning"
    );
    assert_eq!(
        settings("postgres://ostrel@db.example/app").migration_warning(),
        Some("Postgres connections are not encrypted; enable backend.postgres.tls")
    );
}

#[test]
fn a_listen_target_that_skips_the_server_check_is_warned_of_when_the_commands_verify_it() {
    let settings = settings(SECURED_URL)
        .with_listen_url(PLAIN_LISTEN_URL, Some(&unverified()))
        .unwrap();

    assert_eq!(
        settings.warning(),
        Some(
            "Postgres listen connections do not verify the server certificate; unset backend.postgres.tls.insecure_skip_verify"
        )
    );
}

#[test]
fn a_listen_target_is_not_warned_of_when_notifications_are_off() {
    let settings = settings(SECURED_URL)
        .without_notifications()
        .with_listen_url(PLAIN_LISTEN_URL, None)
        .unwrap();

    assert_eq!(settings.warning(), None);
}

#[test]
fn the_commands_are_warned_of_before_the_listen_target() {
    let settings = settings(PLAIN_URL)
        .with_listen_url(PLAIN_LISTEN_URL, None)
        .unwrap();

    assert_eq!(
        settings.warning(),
        Some("Postgres connections are not encrypted; enable backend.postgres.tls")
    );
}
