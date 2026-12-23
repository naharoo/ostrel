use super::*;
use crate::test_support::{valid_config, violation, violations};
use crate::{ConfigDuration, DekScope, KeyProviderKind};

#[test]
fn valid_config_has_no_violations() {
    assert_eq!(valid_config().validate(), Ok(()));
}

#[test]
fn rejects_empty_cluster_name() {
    let mut config = valid_config();
    config.cluster.name = String::new();
    assert_eq!(
        violations(&config),
        violation("cluster.name", ViolationKind::Empty)
    );
}

#[test]
fn reports_every_violation_in_file_order_not_only_the_first() {
    let mut config = valid_config();
    config.listeners.clear();
    config.responders.heartbeat_interval = ConfigDuration::from_secs(11);
    config.crypto.payload_encryption.provider = KeyProviderKind::Static;
    config.housekeeping.reaper_batch = 0;

    assert_eq!(
        violations(&config),
        [
            ("listeners", ViolationKind::Empty),
            (
                "responders.heartbeat_interval",
                ViolationKind::HeartbeatTooLong {
                    heartbeat_interval: ConfigDuration::from_secs(11),
                    lease_ttl: ConfigDuration::from_secs(30),
                },
            ),
            (
                "crypto.payload_encryption.static",
                ViolationKind::Required {
                    when: Condition::KeyProviderIs(KeyProviderKind::Static),
                },
            ),
            ("housekeeping.reaper_batch", ViolationKind::NotPositive),
        ]
        .map(|(key, kind)| (key.to_owned(), kind))
    );
}

#[test]
fn display_names_every_violation_with_its_key() {
    let mut config = valid_config();
    config.cluster.name = String::new();
    config.responders.max_registrations_per_session = 0;

    let error = config.validate().expect_err("config has violations");

    assert_eq!(
        error.to_string(),
        "2 structural violations in the cluster config:\n\
         \x20 `cluster.name`: must not be empty\n\
         \x20 `responders.max_registrations_per_session`: must be greater than zero"
    );
}

#[test]
fn heartbeat_violation_displays_durations_in_the_config_grammar() {
    let kind = ViolationKind::HeartbeatTooLong {
        heartbeat_interval: ConfigDuration::from_millis(1_500),
        lease_ttl: ConfigDuration::from_secs(4),
    };
    assert_eq!(
        kind.to_string(),
        "1s500ms is more than a third of `responders.lease_ttl` (4s)"
    );
}

#[test]
fn keepalive_violation_names_the_ceiling_and_the_rule_of_the_caller() {
    let kind = ViolationKind::KeepaliveTooLong {
        interval: ConfigDuration::from_secs(7_200),
        ceiling: ConfigDuration::from_hours(1),
    };
    assert_eq!(
        kind.to_string(),
        "2h is more than 1h: a caller reads a longer keepalive interval as 1h and breaks the stream after three keepalives missed"
    );
}

#[test]
fn display_of_conditional_violations_names_the_condition() {
    let mut config = valid_config();
    config.crypto.payload_encryption.provider = KeyProviderKind::AwsKms;
    let error = config.validate().expect_err("aws_kms section is missing");
    assert_eq!(
        error.to_string(),
        "1 structural violations in the cluster config:\n\
         \x20 `crypto.payload_encryption.aws_kms`: required when `crypto.payload_encryption.provider` is aws-kms"
    );
    assert_eq!(
        Condition::DekScopeIs(DekScope::Cluster).to_string(),
        "`crypto.payload_encryption.aws_kms.dek_scope` is cluster"
    );
}

#[test]
fn every_condition_names_its_key_and_value_as_written_in_config() {
    let cases = [
        (
            Condition::BackendKindIs(BackendKind::Memory),
            "`backend.kind` is memory",
        ),
        (
            Condition::BackendKindIs(BackendKind::Redis),
            "`backend.kind` is redis",
        ),
        (
            Condition::BackendKindIs(BackendKind::Postgres),
            "`backend.kind` is postgres",
        ),
        (
            Condition::PostgresTlsDisabled,
            "`backend.postgres.tls.enabled` is false",
        ),
        (
            Condition::PostgresNotificationsDisabled,
            "`backend.postgres.notifications.enabled` is false",
        ),
        (
            Condition::RedisModeIs(RedisMode::Standalone),
            "`backend.redis.mode` is standalone",
        ),
        (
            Condition::RedisModeIs(RedisMode::Sentinel),
            "`backend.redis.mode` is sentinel",
        ),
        (
            Condition::RedisTlsDisabled,
            "`backend.redis.tls.enabled` is false",
        ),
        (
            Condition::ListenerKindIs(ListenerKind::Grpc),
            "the listener's `kind` is grpc",
        ),
        (
            Condition::ListenerKindIs(ListenerKind::Http),
            "the listener's `kind` is http",
        ),
        (
            Condition::UiEnabled,
            "`control.ui.enabled` is true, which is its default: set it to false to serve no UI",
        ),
        (
            Condition::QuotaKindIs(QuotaKind::Rate),
            "the quota's `kind` is rate",
        ),
        (
            Condition::QuotaKindIs(QuotaKind::Concurrency),
            "the quota's `kind` is concurrency",
        ),
        (
            Condition::KeyProviderIs(KeyProviderKind::None),
            "`crypto.payload_encryption.provider` is none",
        ),
        (
            Condition::KeyProviderIs(KeyProviderKind::Static),
            "`crypto.payload_encryption.provider` is static",
        ),
        (
            Condition::KeyProviderIs(KeyProviderKind::AwsKms),
            "`crypto.payload_encryption.provider` is aws-kms",
        ),
        (
            Condition::DekScopeIs(DekScope::Cluster),
            "`crypto.payload_encryption.aws_kms.dek_scope` is cluster",
        ),
        (
            Condition::DekScopeIs(DekScope::Tenant),
            "`crypto.payload_encryption.aws_kms.dek_scope` is tenant",
        ),
        (
            Condition::DekScopeIs(DekScope::TenantOp),
            "`crypto.payload_encryption.aws_kms.dek_scope` is tenant_op",
        ),
    ];
    for (condition, expected) in cases {
        assert_eq!(condition.to_string(), expected);
    }
}

#[test]
fn violation_displays_its_key_and_kind() {
    let mut config = valid_config();
    config.backend.kind = BackendKind::Redis;
    let error = config.validate().expect_err("redis section is missing");
    assert_eq!(
        error.violations()[0].to_string(),
        "`backend.redis`: required when `backend.kind` is redis"
    );
}

#[test]
fn http_urls_are_absolute_with_a_host() {
    for url in [
        "https://ostrel.example.com",
        "http://localhost:7790",
        "https://ostrel.example.com/base/",
        "http://[::1]:4317",
    ] {
        assert!(is_http_url(url), "{url}");
    }
    for url in [
        "",
        "ostrel.example.com",
        "ftp://ostrel.example.com",
        "https://",
        "https:///path",
        "https://ostrel example.com",
        "HTTPS//ostrel.example.com",
    ] {
        assert!(!is_http_url(url), "{url}");
    }
}

#[test]
fn an_invalid_identifier_names_the_rule_a_schema_name_follows() {
    assert_eq!(
        ViolationKind::InvalidIdentifier.to_string(),
        "must be a plain Postgres identifier: lowercase ASCII letters, digits and underscores, beginning with a letter or an underscore, at most 63 bytes, and not beginning with `pg_`"
    );
}

#[test]
fn a_disabled_notifications_violation_reads_as_a_sentence() {
    let mut config = valid_config();
    config.backend.kind = BackendKind::Postgres;
    config.backend.postgres = Some(crate::test_support::parse_section(
        "{ url_env: U, notifications: { enabled: false, connections: 2 } }",
    ));
    let error = config
        .validate()
        .expect_err("connections beside disabled notifications");
    assert_eq!(
        error.to_string(),
        "1 structural violations in the cluster config:\n\
         \x20 `backend.postgres.notifications.connections`: not allowed when `backend.postgres.notifications.enabled` is false"
    );
}
