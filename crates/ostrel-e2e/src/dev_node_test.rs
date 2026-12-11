use crate::ports::Ports;

use super::*;

fn ports() -> Ports {
    Ports {
        data: 7001,
        control: 7002,
        ops: 7003,
    }
}

#[tokio::test]
async fn a_dev_node_that_exits_while_it_starts_is_reported_at_once_with_what_it_printed() {
    let started = tokio::time::timeout(Duration::from_secs(10), DevNode::start(Path::new("false")))
        .await
        .expect("an exit is noticed long before the node is given up on");

    let Err(DevNodeError::Exited { status, output }) = started else {
        panic!(
            "a node that exited was not reported as such: {:?}",
            started.err()
        );
    };
    assert_eq!(status.code(), Some(1));
    assert_eq!(output, "");
}

#[test]
fn the_config_of_a_dev_node_binds_loopback_ports_and_names_the_memory_backend() {
    let yaml = config(ports(), None);

    assert!(yaml.contains("backend:\n  kind: memory\n"), "{yaml}");
    assert!(yaml.contains("bind: 127.0.0.1:7001\n"), "{yaml}");
    assert!(yaml.contains("bind: 127.0.0.1:7002\n"), "{yaml}");
    assert!(yaml.contains("bind: 127.0.0.1:7003\n"), "{yaml}");
}

#[test]
fn the_config_of_a_dev_node_loads_as_a_config() {
    let loaded = ostrel_config::ClusterConfig::from_yaml(&config(ports(), None));

    assert!(loaded.is_ok(), "{loaded:?}");
}

#[test]
fn the_config_of_a_dev_node_with_no_op_timeout_sets_no_defaults() {
    assert!(!config(ports(), None).contains("defaults:"));
}

#[test]
fn the_config_of_a_dev_node_with_an_op_timeout_sets_it_for_every_op_in_milliseconds() {
    let yaml = config(ports(), Some(Duration::from_hours(1)));

    assert!(
        yaml.contains("defaults:\n  op_policy:\n    timeout: 3600000ms\n"),
        "{yaml}"
    );
}

#[test]
fn the_config_of_a_dev_node_with_an_op_timeout_loads_as_a_config() {
    let loaded =
        ostrel_config::ClusterConfig::from_yaml(&config(ports(), Some(Duration::from_hours(1))));

    assert!(loaded.is_ok(), "{loaded:?}");
}
