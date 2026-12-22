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

/// The modules of the remote run: the rig, the run path, the connections body and the reset.
const REMOTE_MODULES: [(&str, &str); 4] = [
    ("remote_rig.rs", include_str!("remote_rig.rs")),
    ("remote_run.rs", include_str!("remote_run.rs")),
    (
        "remote_connections.rs",
        include_str!("remote_connections.rs"),
    ),
    ("remote_reset.rs", include_str!("remote_reset.rs")),
];

fn production(source: &str) -> &str {
    source.split("#[cfg(test)]").next().unwrap_or(source)
}

/// The remote rig starts no node, no Redis and no container and reads no `/proc`: no module of the remote run names
/// what starts one, or the local rig that does. It does start Responder processes, on the bench host, through
/// `ResponderProcess`, and runs the reset command the environment gives it; neither is a node. This holds that
/// nobody edits these modules to start a node without the test noticing; that no other module of the binary is
/// made to start one for them is the constructor of `NodeProcess` being private to the local rig's module.
#[test]
fn the_modules_of_the_remote_run_name_nothing_that_starts_a_node_a_redis_or_a_container_or_reads_proc()
 {
    for (module, source) in REMOTE_MODULES {
        for forbidden in [
            "/proc",
            "NodeProcess::of",
            "LocalRig",
            "DevNode",
            "Cluster",
            "ostrel_e2e::redis",
            "ostrel_e2e::node",
            "ostrel_e2e::cluster",
            "testcontainers",
            "Redis::start",
            "docker",
        ] {
            assert!(
                !production(source).contains(forbidden),
                "{module} names `{forbidden}`"
            );
        }
    }
}

/// Only the reset names a command to run, and it runs the one the environment gave.
#[test]
fn only_the_reset_starts_a_process_of_its_own_and_the_responders_go_through_their_type() {
    for (module, source) in REMOTE_MODULES {
        let starts = production(source).contains("Command::new");
        assert_eq!(starts, module == "remote_reset.rs", "{module}");
    }
}
