use super::node_of;

#[test]
fn things_go_round_the_nodes_in_turn() {
    assert_eq!(
        (0..7).map(|number| node_of(number, 3)).collect::<Vec<_>>(),
        [0, 1, 2, 0, 1, 2, 0]
    );
}

#[test]
fn a_rig_of_no_node_sends_everything_to_the_first() {
    assert_eq!(node_of(5, 0), 0);
}

/// The remote rig starts no node, no Redis and no container and reads no process: nothing in its module can name
/// what would, and the one way to a node's process (`NodeProcess`) has a constructor private to the module of the
/// local rig, which the remote rig does not call.
#[test]
fn the_module_of_the_remote_rig_has_no_way_to_start_or_read_a_node() {
    let source = include_str!("remote_rig.rs");
    let production = source
        .split("#[cfg(test)]")
        .next()
        .expect("a module has a first part");
    for forbidden in [
        "/proc",
        "NodeProcess::of",
        "DevNode",
        "Cluster",
        "Redis::start",
        "testcontainers",
        "Command::new",
        "std::process",
    ] {
        assert!(
            !production.contains(forbidden),
            "the remote rig names `{forbidden}`"
        );
    }
}
