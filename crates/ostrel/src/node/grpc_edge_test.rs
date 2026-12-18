use super::*;

fn listener(max_streams_per_user: u32) -> ostrel_config::ListenerConfig {
    serde_json::from_value(serde_json::json!({
        "name": "internal", "kind": "grpc", "bind": "0.0.0.0:7700",
        "max_streams_per_user": max_streams_per_user,
    }))
    .unwrap()
}

#[test]
fn a_grpc_listener_lets_a_user_hold_sixty_four_long_streams_unless_it_says_otherwise() {
    let default: ostrel_config::ListenerConfig = serde_json::from_value(serde_json::json!({
        "name": "internal", "kind": "grpc", "bind": "0.0.0.0:7700"
    }))
    .unwrap();

    assert_eq!(user_streams(&default).cap(), 64);
}

#[test]
fn a_grpc_listener_lets_a_user_hold_the_streams_its_config_names() {
    assert_eq!(user_streams(&listener(5)).cap(), 5);
    assert_eq!(user_streams(&listener(1)).cap(), 1);
}

#[test]
fn every_listener_has_streams_of_its_own() {
    let streams = (user_streams(&listener(64)), user_streams(&listener(64)));

    assert!(!streams.0.shares_slots_with(&streams.1));
}

#[test]
fn the_node_installs_the_cap_on_every_grpc_listener_and_no_other_streams() {
    let node = include_str!("mod.rs");

    assert_eq!(
        node.matches("user_streams: grpc_edge::user_streams(listener),")
            .count(),
        1,
        "the one place a Gateway service is made takes its streams from this module"
    );
    assert!(
        !node.contains("UserStreams::"),
        "the node builds no streams of its own, which could be unbounded"
    );
}
