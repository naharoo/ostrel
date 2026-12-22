//! The remote rig of `ostrel-bench` against a local cluster of three nodes on Redis, given only what an
//! environment would give it: the nodes' endpoints, a client's credentials, a control token, the Backend's url and a
//! key prefix.
//!
//! The harness is the `ostrel-bench` binary, run as the bench host runs it. It is not built by `just test`, which
//! excludes this crate, and a binary of another package has no `CARGO_BIN_EXE_` here, so the test builds it with
//! the cargo that runs the test, into the target directory the nodes' binary sits in. A build that fails fails the
//! test with cargo's own output; nothing is skipped.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use ostrel_e2e::node_config::{CLIENT_ID, CLIENT_SECRET, Extra};
use tokio::process::Command;

use crate::support::{Test, cluster_with, options};

const NODE_BINARY: &str = env!("CARGO_BIN_EXE_ostrel-e2e-node");
const RESPONDER_BINARY: &str = env!("CARGO_BIN_EXE_ostrel-e2e-responder");

/// The longest the build of the harness, and then its run of every benchmark, may take before the test fails
/// saying which it was waiting for.
const BUILD_BOUND: Duration = Duration::from_mins(40);
const RUN_BOUND: Duration = Duration::from_mins(60);

const HTTP_LISTENER: &str = "  - name: bench-web\n    kind: http\n    bind: 127.0.0.1:0\n    require_client_auth: true\n    http:\n      max_sync_wait: 30s";

/// What the remote rig allows, in the order it measures them.
const ALLOWED: [&str; 12] = [
    "unary",
    "storm",
    "http",
    "watch",
    "retry",
    "claim",
    "branches",
    "waiters",
    "herd",
    "connections",
    "streams",
    "stream-window",
];

const RUNS: usize = 2;
const CONNECTIONS_PER_NODE: usize = 30;
const NODES: usize = 3;

/// The `ostrel-bench` binary, built beside the nodes' binary with the cargo that runs this test.
async fn harness_binary() -> Result<PathBuf, Box<dyn Error>> {
    let profile_dir = Path::new(NODE_BINARY)
        .parent()
        .ok_or("the node binary has no directory")?;
    let target_dir = profile_dir
        .parent()
        .ok_or("the profile directory of the node binary has no parent")?;
    let cargo = std::env::var("CARGO")
        .map_err(|_unset| "cargo did not say which cargo runs this test (`CARGO`)")?;
    let mut build = Command::new(cargo);
    build
        .args([
            "build",
            "--locked",
            "--package",
            "ostrel-bench",
            "--bin",
            "ostrel-bench",
            "--target-dir",
        ])
        .arg(target_dir)
        .kill_on_drop(true);
    if profile_dir
        .file_name()
        .is_some_and(|name| name == "release")
    {
        build.arg("--release");
    }
    let built = tokio::time::timeout(BUILD_BOUND, build.output())
        .await
        .map_err(|_elapsed| format!("building ostrel-bench took longer than {BUILD_BOUND:?}"))??;
    if !built.status.success() {
        return Err(format!(
            "building ostrel-bench failed with {}:\n{}",
            built.status,
            String::from_utf8_lossy(&built.stderr)
        )
        .into());
    }
    let binary = profile_dir.join("ostrel-bench");
    if !binary.is_file() {
        return Err(format!("the build left no {}", binary.display()).into());
    }
    Ok(binary)
}

fn lines_containing<'a>(text: &'a str, needle: &str) -> Vec<&'a str> {
    text.lines().filter(|line| line.contains(needle)).collect()
}

fn runs_of(name: &str) -> usize {
    if matches!(name, "connections" | "stream-window") {
        1
    } else {
        RUNS
    }
}

#[tokio::test]
async fn the_remote_rig_measures_every_benchmark_it_allows_on_a_cluster_it_did_not_start() -> Test {
    let mut cluster_options = options(NODES);
    cluster_options.extra = Extra {
        more_listeners: vec![HTTP_LISTENER.to_owned()],
        ..Extra::default()
    };
    let cluster = cluster_with(cluster_options).await?;
    let harness = harness_binary().await?;
    let resets = cluster.dir().join("resets.txt");

    let mut command = Command::new(&harness);
    command.arg("remote");
    for index in 0..NODES {
        let node = cluster.node(index);
        let http = node
            .listener_endpoint("bench-web", "http")
            .ok_or("a node took no port for the HTTP Listener")?;
        command.args([
            "--node",
            &format!(
                "{},{},{},{http}",
                node.data_endpoint(),
                node.control_url(),
                node.ops_url()
            ),
        ]);
    }
    command
        .args(["--client-id", CLIENT_ID])
        .args(["--client-secret-env", "BENCH_CLIENT_SECRET"])
        .args(["--control-token-env", "BENCH_CONTROL_TOKEN"])
        .args(["--backend-url-env", "BENCH_BACKEND_URL"])
        .args(["--key-prefix", &format!("{}:", cluster.cluster_name())])
        .args([
            "--reset-command",
            &format!("echo reset >> '{}'", resets.display()),
        ])
        .args(["--responder-binary", RESPONDER_BINARY])
        .args(["--runs", &RUNS.to_string()])
        .args(["--calls", "100"])
        .args(["--watch-connections", "4"])
        .args(["--connections", &CONNECTIONS_PER_NODE.to_string()])
        .env("BENCH_CLIENT_SECRET", CLIENT_SECRET)
        .env("BENCH_CONTROL_TOKEN", cluster.admin_token()?)
        .env("BENCH_BACKEND_URL", cluster.redis.url())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    for name in ALLOWED {
        command.args(["--only", name]);
    }

    let ran = tokio::time::timeout(RUN_BOUND, command.output())
        .await
        .map_err(|_elapsed| {
            format!("the remote rig took longer than {RUN_BOUND:?} to measure every benchmark")
        })??;
    let stdout = String::from_utf8_lossy(&ran.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&ran.stderr).into_owned();
    assert!(
        ran.status.success(),
        "the harness ended with {}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        ran.status
    );

    for index in 0..NODES {
        let line = format!("node {} announces version", cluster.node(index).ops_url());
        let announced = lines_containing(&stdout, &line);
        assert_eq!(announced.len(), 1, "{line}\n{stdout}");
        assert!(
            announced.iter().all(|line| line.ends_with(": supported")),
            "{announced:?}"
        );
    }

    for name in ALLOWED {
        let runs = runs_of(name);
        for run in 1..=runs {
            let progress = format!("[redis] {name}, run {run} of {runs} ...");
            assert_eq!(
                lines_containing(&stdout, &progress).len(),
                1,
                "{progress}\n{stdout}"
            );
        }
    }
    assert!(!stdout.contains("not measured"), "{stdout}");
    assert!(!stdout.contains("not in every run"), "{stdout}");
    for row in [
        "[redis] unary call, 1 in flight",
        "[redis] unary call, 64 in flight",
        "[redis] http call, 64 in flight",
        "[redis] call watch open, 1 parties",
        "[redis] plain call to the retried op",
    ] {
        assert_eq!(lines_containing(&stdout, row).len(), 1, "{row}\n{stdout}");
    }

    let reset_lines = std::fs::read_to_string(&resets)?;
    assert_eq!(reset_lines.lines().count(), ALLOWED.len(), "{reset_lines}");

    for name in ALLOWED {
        for run in 1..=runs_of(name) {
            let line = format!("valkey over {name} run {run}:");
            assert_eq!(
                lines_containing(&stdout, &line).len(),
                1,
                "{line}\n{stdout}"
            );
        }
    }

    let held = CONNECTIONS_PER_NODE * NODES;
    let agreed =
        format!("connections cross-check over {NODES} nodes: held {held}, /metrics {held}: agree");
    assert_eq!(lines_containing(&stdout, &agreed).len(), 1, "{stdout}");

    assert_eq!(
        lines_containing(
            &stdout,
            "node process: not read, the remote rig started no node"
        )
        .len(),
        1,
        "{stdout}"
    );
    assert!(!stdout.contains("node CPU per call"), "{stdout}");
    Ok(())
}
