use ostrel_config::ClusterConfig;

use super::*;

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
fn extra_sections_are_appended_to_the_file() {
    let extra = Extra {
        auth_lines: vec!["# an auth line".to_owned()],
        sections: vec!["registry:\n  ownership: []".to_owned()],
    };

    let rendered = NodeConfig { extra, ..config() }.render();

    assert!(rendered.ends_with("# an auth line\nregistry:\n  ownership: []\n"));
}

#[test]
fn the_signing_keys_are_one_active_key() {
    let keys: serde_json::Value =
        serde_json::from_str(&signing_keys()).expect("the signing keys are JSON");

    assert_eq!(keys["keys"][0]["status"], "active");
    assert_eq!(keys["keys"].as_array().map(Vec::len), Some(1));
}
