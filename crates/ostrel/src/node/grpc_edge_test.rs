use super::*;

#[test]
fn a_grpc_listener_lets_a_user_hold_sixty_four_long_streams() {
    assert_eq!(user_streams().cap(), 64);
}

#[test]
fn every_listener_has_streams_of_its_own() {
    let streams = (user_streams(), user_streams());

    assert!(!streams.0.shares_slots_with(&streams.1));
}

#[test]
fn the_node_installs_the_cap_on_every_grpc_listener_and_no_other_streams() {
    let node = include_str!("mod.rs");

    assert_eq!(
        node.matches("user_streams: grpc_edge::user_streams(),")
            .count(),
        1,
        "the one place a Gateway service is made takes its streams from this module"
    );
    assert!(
        !node.contains("UserStreams::"),
        "the node builds no streams of its own, which could be unbounded"
    );
}
