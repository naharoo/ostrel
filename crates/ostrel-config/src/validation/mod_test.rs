use crate::ConfigDuration;

use super::*;
use crate::test_support::{valid_config, violation, violations};
use crate::{DekScope, KeyProviderKind};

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
fn display_of_conditional_violations_names_the_condition() {
    let mut config = valid_config();
    config.crypto.payload_encryption.provider = KeyProviderKind::AwsKms;
    let error = config.validate().expect_err("aws_kms section is missing");
    assert!(
        error.to_string().contains(
            "`crypto.payload_encryption.aws_kms`: required when `crypto.payload_encryption.provider` is aws-kms"
        ),
        "{error}"
    );
    assert_eq!(
        Condition::DekScopeIs(DekScope::Cluster).to_string(),
        "`crypto.payload_encryption.aws_kms.dek_scope` is cluster"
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
