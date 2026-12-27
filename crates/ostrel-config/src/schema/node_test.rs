use super::*;
use crate::test_support::parse_section;

use crate::ConfigDuration;

#[test]
fn node_defaults_match_the_spec() {
    let node: NodeConfig = parse_section("{}");
    assert_eq!(node.drain_timeout, ConfigDuration::from_secs(30));
    assert_eq!(node.stream_drain_grace, ConfigDuration::from_secs(5));
    assert_eq!(node.shutdown_grace, ConfigDuration::from_secs(5));
    assert_eq!(node.ready_grace, ConfigDuration::from_secs(0));
    assert_eq!(node.admission_queue_bound, 8192);
    assert_eq!(node.admission_max_in_flight, 128);
}

#[test]
fn the_admission_pacing_keys_are_read_and_leave_each_other_alone() {
    let bound: NodeConfig = parse_section("admission_queue_bound: 10\n");
    assert_eq!(bound.admission_queue_bound, 10);
    assert_eq!(bound.admission_max_in_flight, 128);

    let cap: NodeConfig = parse_section("admission_max_in_flight: 4\n");
    assert_eq!(cap.admission_max_in_flight, 4);
    assert_eq!(cap.admission_queue_bound, 8192);
}

#[test]
fn a_negative_admission_pacing_key_is_refused_by_the_parser() {
    for key in ["admission_queue_bound", "admission_max_in_flight"] {
        let error = crate::test_support::section_error::<NodeConfig>(&format!("{key}: -1\n"));
        assert_eq!(
            error.location(),
            Some(crate::Location {
                line: 1,
                column: u64::try_from(key.len() + 3).expect("a key is short")
            }),
            "{key}"
        );
    }
}

#[test]
fn the_ready_grace_is_read_from_its_key_and_leaves_the_other_node_keys_alone() {
    let node: NodeConfig = parse_section("ready_grace: 2s\n");

    assert_eq!(node.ready_grace, ConfigDuration::from_secs(2));
    assert_eq!(node.drain_timeout, ConfigDuration::from_secs(30));
    assert_eq!(node.shutdown_grace, ConfigDuration::from_secs(5));
}

#[test]
fn the_shutdown_grace_is_read_from_its_key_and_leaves_the_other_node_keys_alone() {
    let node: NodeConfig = parse_section("shutdown_grace: 250ms\n");

    assert_eq!(node.shutdown_grace, ConfigDuration::from_millis(250));
    assert_eq!(node.drain_timeout, ConfigDuration::from_secs(30));
    assert_eq!(node.stream_drain_grace, ConfigDuration::from_secs(5));
}

#[test]
fn ops_bind_defaults_to_port_9090_on_all_interfaces() {
    let ops: OpsConfig = parse_section("{}");
    assert_eq!(ops.bind.to_string(), "0.0.0.0:9090");
}

#[test]
fn ops_bind_rejects_address_without_port() {
    let error = crate::test_support::section_error::<OpsConfig>("bind: localhost\n");
    assert_eq!(
        error.message(),
        "`localhost` has no port; expected host:port"
    );
}

#[test]
fn housekeeping_defaults_match_the_spec() {
    let housekeeping: HousekeepingConfig = parse_section("{}");
    assert_eq!(
        housekeeping,
        HousekeepingConfig {
            reaper_interval: ConfigDuration::from_secs(1),
            reaper_batch: 100,
            sweep_interval: ConfigDuration::from_secs(30),
            sweep_batch: 1000,
            poll_interval: ConfigDuration::from_secs(1),
            contracts_poll_interval: ConfigDuration::from_secs(10),
            dispatch_grace: ConfigDuration::from_secs(5),
            wait_recheck_interval: ConfigDuration::from_secs(2),
            stop_grace: None,
            claim_grace: ConfigDuration::from_secs(5),
            invoke_keepalive_interval: ConfigDuration::from_secs(30),
            local_group_weight: 0,
        }
    );
}

#[test]
fn housekeeping_local_group_weight_is_off_until_configured() {
    let configured: HousekeepingConfig = parse_section("local_group_weight: 3\n");

    assert_eq!(
        (
            HousekeepingConfig::default().local_group_weight,
            configured.local_group_weight
        ),
        (0, 3)
    );
}

#[test]
fn housekeeping_rejects_a_negative_local_group_weight() {
    let error =
        crate::test_support::section_error::<HousekeepingConfig>("local_group_weight: -1\n");

    assert_eq!(
        error.location(),
        Some(crate::Location {
            line: 1,
            column: 21
        })
    );
}

#[test]
fn housekeeping_stop_grace_is_set_when_configured() {
    let housekeeping: HousekeepingConfig = parse_section("stop_grace: 5m\n");
    assert_eq!(housekeeping.stop_grace, Some(ConfigDuration::from_mins(5)));
}

#[test]
fn housekeeping_rejects_negative_batch() {
    let error = crate::test_support::section_error::<HousekeepingConfig>("reaper_batch: -1\n");
    assert_eq!(
        error.location(),
        Some(crate::Location {
            line: 1,
            column: 15
        })
    );
}
