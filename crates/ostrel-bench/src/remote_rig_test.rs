use super::{node_of, push_refusal};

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

/// The modules the remote run can reach, read from the `mod` lines of `main.rs` and the `pub mod` lines of `lib.rs`:
/// every one but the local rig, the decomposition that reads a node's `/proc` and the CPU affinity of a node's
/// process, which the remote run refuses and cannot reach.
fn reachable_modules() -> Vec<(String, String)> {
    let source_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let declared = |file: &str, keyword: &str| -> Vec<String> {
        std::fs::read_to_string(source_dir.join(file))
            .expect("a module root is readable")
            .lines()
            .filter_map(|line| line.strip_prefix(keyword)?.strip_suffix(';'))
            .map(str::to_owned)
            .collect()
    };
    let mut names = declared("main.rs", "mod ");
    names.extend(declared("lib.rs", "pub mod "));
    names
        .into_iter()
        .filter(|name| !LOCAL_ONLY.contains(&name.as_str()))
        .map(|name| {
            let file = format!("{name}.rs");
            let text =
                std::fs::read_to_string(source_dir.join(&file)).expect("a module is readable");
            (file, text)
        })
        .collect()
}

/// The local rig, which starts nodes and a Redis, the decomposition of a node's `/proc`, the CPU affinity of a node's
/// process and the connection capacity read from a local node's `/proc`.
const LOCAL_ONLY: [&str; 6] = [
    "rig",
    "decompose",
    "local_connections",
    "decomposition",
    "affinity",
    "connections",
];

fn production(source: &str) -> &str {
    source.split("#[cfg(test)]").next().unwrap_or(source)
}

#[test]
fn the_modules_the_remote_run_can_reach_are_the_ones_the_binary_declares_without_the_local_rig() {
    let names: Vec<String> = reachable_modules()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    for expected in [
        "benches.rs",
        "cloud.rs",
        "remote_rig.rs",
        "remote_run.rs",
        "stream_benches.rs",
        "held_connections.rs",
        "reset.rs",
        "remote_reset.rs",
        "table.rs",
    ] {
        assert!(
            names.iter().any(|name| name == expected),
            "{expected} is not scanned: {names:?}"
        );
    }
    for local in ["rig.rs", "affinity.rs", "decomposition.rs"] {
        assert!(!names.iter().any(|name| name == local), "{names:?}");
    }
}

/// The remote rig starts no node, no Redis and no container and reads no `/proc`: no module the remote run reaches
/// names what starts one, or the local rig that does. This holds that nobody edits one of them to start a node
/// without the test noticing; that none is made to start one for them is the constructor of `NodeProcess` being
/// private to the local rig's module.
#[test]
fn no_module_the_remote_run_reaches_names_what_starts_a_node_a_redis_or_a_container_or_reads_proc()
{
    for (module, source) in reachable_modules() {
        for forbidden in [
            "/proc/",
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
                !production(&source).contains(forbidden),
                "{module} names `{forbidden}`"
            );
        }
    }
}

/// Only the reset names a program to run, whatever it calls it: any path to a process type is out of every other
/// module, so renaming the type on import does not get past this.
#[test]
fn only_the_reset_reaches_a_process_type_and_the_responders_go_through_their_own() {
    for (module, source) in reachable_modules() {
        let production = production(&source);
        let reaches = ["tokio::process", "std::process"]
            .iter()
            .any(|spelling| production.contains(spelling))
            || production
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| word == "Command");
        assert_eq!(reaches, module == "remote_reset.rs", "{module}");
    }
}

#[test]
fn a_refused_contract_is_told_with_the_status_and_the_problem_the_node_gave() {
    assert_eq!(
        push_refusal(
            "acme.billing.v1",
            "http://10.0.0.1:7790",
            reqwest::StatusCode::UNAUTHORIZED,
            r#"{"detail":"the bearer token is not valid"}"#
        ),
        r#"acme.billing.v1 was refused by http://10.0.0.1:7790: 401 Unauthorized: {"detail":"the bearer token is not valid"}"#
    );
}
