use crate::test_support::{valid_config, violation, violations};
use crate::{ClusterConfig, ConfigDuration, HousekeepingConfig, ViolationKind};

fn responders(lease_ttl: ConfigDuration, heartbeat_interval: ConfigDuration) -> ClusterConfig {
    let mut config = valid_config();
    config.responders.lease_ttl = lease_ttl;
    config.responders.heartbeat_interval = heartbeat_interval;
    config
}

fn heartbeat_too_long(
    heartbeat_interval: ConfigDuration,
    lease_ttl: ConfigDuration,
) -> Vec<(String, ViolationKind)> {
    violation(
        "responders.heartbeat_interval",
        ViolationKind::HeartbeatTooLong {
            heartbeat_interval,
            lease_ttl,
        },
    )
}

#[test]
fn heartbeat_of_exactly_a_third_of_lease_ttl_passes() {
    let config = responders(ConfigDuration::from_secs(30), ConfigDuration::from_secs(10));
    assert_eq!(violations(&config), []);
}

#[test]
fn rejects_heartbeat_longer_than_a_third_of_lease_ttl() {
    let lease_ttl = ConfigDuration::from_secs(30);
    let heartbeat = ConfigDuration::from_secs(11);
    assert_eq!(
        violations(&responders(lease_ttl, heartbeat)),
        heartbeat_too_long(heartbeat, lease_ttl)
    );
}

#[test]
fn heartbeat_bound_is_exact_when_lease_ttl_is_not_divisible_by_three() {
    let lease_ttl = ConfigDuration::from_secs(10);
    assert_eq!(
        violations(&responders(lease_ttl, ConfigDuration::from_millis(3_333))),
        []
    );
    let just_over = ConfigDuration::from_millis(3_334);
    assert_eq!(
        violations(&responders(lease_ttl, just_over)),
        heartbeat_too_long(just_over, lease_ttl)
    );
}

#[test]
fn heartbeat_too_large_to_triple_is_rejected_without_overflow() {
    let lease_ttl = ConfigDuration::from_secs(30);
    assert_eq!(
        violations(&responders(lease_ttl, ConfigDuration::MAX)),
        heartbeat_too_long(ConfigDuration::MAX, lease_ttl)
    );
}

#[test]
fn rejects_zero_lease_ttl_and_heartbeat() {
    assert_eq!(
        violations(&responders(ConfigDuration::ZERO, ConfigDuration::ZERO)),
        [
            ("responders.lease_ttl", ViolationKind::NotPositive),
            ("responders.heartbeat_interval", ViolationKind::NotPositive),
        ]
        .map(|(key, kind)| (key.to_owned(), kind))
    );
}

#[test]
fn rejects_zero_max_registrations_per_session() {
    let mut config = valid_config();
    config.responders.max_registrations_per_session = 0;
    assert_eq!(
        violations(&config),
        violation(
            "responders.max_registrations_per_session",
            ViolationKind::NotPositive
        )
    );
}

#[test]
fn rejects_each_zero_housekeeping_interval_and_batch() {
    type SetZero = fn(&mut HousekeepingConfig);
    let cases: [(&str, SetZero); 8] = [
        ("reaper_interval", |h| {
            h.reaper_interval = ConfigDuration::ZERO;
        }),
        ("reaper_batch", |h| h.reaper_batch = 0),
        ("sweep_interval", |h| {
            h.sweep_interval = ConfigDuration::ZERO;
        }),
        ("sweep_batch", |h| h.sweep_batch = 0),
        ("poll_interval", |h| h.poll_interval = ConfigDuration::ZERO),
        ("contracts_poll_interval", |h| {
            h.contracts_poll_interval = ConfigDuration::ZERO;
        }),
        ("wait_recheck_interval", |h| {
            h.wait_recheck_interval = ConfigDuration::ZERO;
        }),
        ("invoke_keepalive_interval", |h| {
            h.invoke_keepalive_interval = ConfigDuration::ZERO;
        }),
    ];
    for (key, set_zero) in cases {
        let mut config = valid_config();
        set_zero(&mut config.housekeeping);
        assert_eq!(
            violations(&config),
            violation(&format!("housekeeping.{key}"), ViolationKind::NotPositive),
            "{key}"
        );
    }
}

fn keepalive_interval_of(interval: ConfigDuration) -> ClusterConfig {
    let mut config = valid_config();
    config.housekeeping.invoke_keepalive_interval = interval;
    config
}

#[test]
fn an_invoke_keepalive_interval_of_exactly_the_ceiling_is_allowed() {
    assert_eq!(
        violations(&keepalive_interval_of(ConfigDuration::from_hours(1))),
        []
    );
}

#[test]
fn an_invoke_keepalive_interval_above_the_ceiling_is_refused_by_the_millisecond() {
    let interval = ConfigDuration::from_millis(3_600_001);
    assert_eq!(
        violations(&keepalive_interval_of(interval)),
        violation(
            "housekeeping.invoke_keepalive_interval",
            ViolationKind::KeepaliveTooLong {
                interval,
                ceiling: ConfigDuration::from_hours(1),
            }
        )
    );
}

#[test]
fn a_zero_invoke_keepalive_interval_is_not_positive_and_not_too_long() {
    assert_eq!(
        violations(&keepalive_interval_of(ConfigDuration::ZERO)),
        violation(
            "housekeeping.invoke_keepalive_interval",
            ViolationKind::NotPositive
        )
    );
}

#[test]
fn zero_graces_are_allowed() {
    let mut config = valid_config();
    config.housekeeping.dispatch_grace = ConfigDuration::ZERO;
    config.housekeeping.claim_grace = ConfigDuration::ZERO;
    config.housekeeping.stop_grace = Some(ConfigDuration::ZERO);
    assert_eq!(violations(&config), []);
}

#[test]
fn rejects_a_zero_shutdown_grace_which_would_cut_the_ops_port_before_it_answers_once() {
    let mut config = valid_config();
    config.node.shutdown_grace = ConfigDuration::ZERO;

    assert_eq!(
        violations(&config),
        violation("node.shutdown_grace", ViolationKind::NotPositive)
    );
}

#[test]
fn accepts_the_smallest_shutdown_grace() {
    let mut config = valid_config();
    config.node.shutdown_grace = ConfigDuration::from_millis(1);

    assert_eq!(config.validate(), Ok(()));
}

fn paced(queue_bound: u32, max_in_flight: u32) -> ClusterConfig {
    let mut config = valid_config();
    config.node.admission_queue_bound = queue_bound;
    config.node.admission_max_in_flight = max_in_flight;
    config
}

#[test]
fn rejects_a_zero_admission_queue_bound() {
    assert_eq!(
        violations(&paced(0, 128)),
        violation("node.admission_queue_bound", ViolationKind::NotPositive)
    );
}

#[test]
fn rejects_a_zero_admission_cap() {
    assert_eq!(
        violations(&paced(8192, 0)),
        violation("node.admission_max_in_flight", ViolationKind::NotPositive)
    );
}

#[test]
fn rejects_both_admission_pacing_keys_at_zero_one_violation_each_in_key_order() {
    assert_eq!(
        violations(&paced(0, 0)),
        [
            (
                "node.admission_queue_bound".to_owned(),
                ViolationKind::NotPositive
            ),
            (
                "node.admission_max_in_flight".to_owned(),
                ViolationKind::NotPositive
            ),
        ]
    );
}

#[test]
fn the_admission_pacing_keys_are_independent_so_a_bound_under_the_cap_and_the_smallest_pair_pass() {
    assert_eq!(violations(&paced(1, 128)), []);
    assert_eq!(violations(&paced(128, 128)), []);
    assert_eq!(violations(&paced(1, 1)), []);
}

fn drains(grace: ConfigDuration, drain_timeout: ConfigDuration) -> ClusterConfig {
    let mut config = valid_config();
    config.node.stream_drain_grace = grace;
    config.node.drain_timeout = drain_timeout;
    config
}

#[test]
fn a_stream_drain_grace_just_under_the_drain_timeout_passes() {
    let config = drains(
        ConfigDuration::from_millis(29_999),
        ConfigDuration::from_secs(30),
    );
    assert_eq!(violations(&config), []);
}

#[test]
fn a_stream_drain_grace_equal_to_the_drain_timeout_is_refused() {
    let grace = ConfigDuration::from_secs(30);
    assert_eq!(
        violations(&drains(grace, grace)),
        violation(
            "node.stream_drain_grace",
            ViolationKind::StreamDrainGraceTooLong {
                grace,
                drain_timeout: grace
            }
        )
    );
}

#[test]
fn a_stream_drain_grace_above_the_drain_timeout_is_refused() {
    let grace = ConfigDuration::from_secs(31);
    let drain_timeout = ConfigDuration::from_secs(30);
    assert_eq!(
        violations(&drains(grace, drain_timeout)),
        violation(
            "node.stream_drain_grace",
            ViolationKind::StreamDrainGraceTooLong {
                grace,
                drain_timeout
            }
        )
    );
}

#[test]
fn a_zero_stream_drain_grace_passes() {
    let config = drains(ConfigDuration::from_secs(0), ConfigDuration::from_secs(30));
    assert_eq!(violations(&config), []);
}

#[test]
fn rejects_zero_audit_retention_and_zero_retained_revisions() {
    let mut config = valid_config();
    config.audit.retention = ConfigDuration::from_secs(0);
    config.registry.retained_revisions = 0;

    assert_eq!(
        violations(&config),
        [
            ("audit.retention".to_owned(), ViolationKind::NotPositive),
            (
                "registry.retained_revisions".to_owned(),
                ViolationKind::NotPositive
            ),
        ]
    );
}

#[test]
fn accepts_the_smallest_audit_retention_and_one_retained_revision() {
    let mut config = valid_config();
    config.audit.retention = ConfigDuration::from_secs(1);
    config.registry.retained_revisions = 1;

    assert_eq!(violations(&config), []);
}
