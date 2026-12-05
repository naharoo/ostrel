use crate::ports::Ports;

use super::*;

fn ports() -> Ports {
    Ports {
        data: 7001,
        control: 7002,
        ops: 7003,
    }
}

#[test]
fn the_config_of_a_dev_node_binds_loopback_ports_and_names_the_memory_backend() {
    let yaml = config(ports());

    assert!(yaml.contains("backend:\n  kind: memory\n"), "{yaml}");
    assert!(yaml.contains("bind: 127.0.0.1:7001\n"), "{yaml}");
    assert!(yaml.contains("bind: 127.0.0.1:7002\n"), "{yaml}");
    assert!(yaml.contains("bind: 127.0.0.1:7003\n"), "{yaml}");
}

#[test]
fn the_config_of_a_dev_node_loads_as_a_config() {
    let loaded = ostrel_config::ClusterConfig::from_yaml(&config(ports()));

    assert!(loaded.is_ok(), "{loaded:?}");
}
