//! The remote rig of `ostrel-bench` against a local cluster of three nodes on Redis, given only what an
//! environment would give it: the nodes' endpoints, a client's credentials, a control token, the Backend's url and a
//! key prefix.
//!
//! The harness is the `ostrel-bench` binary, run as the bench host runs it. It is not built by `just test`, which
//! excludes this crate, and a binary of another package has no `CARGO_BIN_EXE_` here, so each test builds it with
//! the cargo that runs the test, into the target directory the nodes' binary sits in. A build that fails fails the
//! test with cargo's own output; nothing is skipped.
//!
//! The benchmarks it allows are measured by three tests, each on a cluster of its own, so that the two that take
//! minutes (`waiters`, `herd`: the Backend port measured in process) do not hold up the others.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::config_options::{ConfigOptions, RetrySpec};
use ostrel_e2e::node_config::{CLIENT_ID, CLIENT_SECRET, Extra};
use ostrel_gateway_proto::ostrel::Jitter;
use tokio::process::Command;

use crate::support::{Test, options};

const NODE_BINARY: &str = env!("CARGO_BIN_EXE_ostrel-e2e-node");
const RESPONDER_BINARY: &str = env!("CARGO_BIN_EXE_ostrel-e2e-responder");

/// The longest the build of the harness, and then its run, may take before the test fails saying which it was
/// waiting for.
const BUILD_BOUND: Duration = Duration::from_mins(40);
const RUN_BOUND: Duration = Duration::from_mins(60);

/// The HTTP Listener the bench environment's configuration gives each node.
const HTTP_LISTENER: &str = "  - name: bench-web\n    kind: http\n    bind: 127.0.0.1:0\n    require_client_auth: true\n    http:\n      max_sync_wait: 30s";

/// The retry policy the bench environment's configuration gives each node, which the `retry` benchmark measures.
const RETRY_BACKOFF: Duration = Duration::from_millis(500);

const NODES: usize = 3;

/// What one run of the harness printed and what its reset command wrote.
struct Ran {
    stdout: String,
    resets: String,
    ops_urls: Vec<String>,
}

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
    let compiled = tokio::time::timeout(BUILD_BOUND, build.output())
        .await
        .map_err(|_elapsed| format!("building ostrel-bench took longer than {BUILD_BOUND:?}"))??;
    if !compiled.status.success() {
        return Err(format!(
            "building ostrel-bench failed with {}:\n{}",
            compiled.status,
            String::from_utf8_lossy(&compiled.stderr)
        )
        .into());
    }
    let binary = profile_dir.join("ostrel-bench");
    if !binary.is_file() {
        return Err(format!("the build left no {}", binary.display()).into());
    }
    Ok(binary)
}

async fn cluster_as_the_bench_environment_configures_it() -> Result<Cluster, Box<dyn Error>> {
    let mut cluster_options = options(NODES);
    cluster_options.extra = Extra {
        more_listeners: vec![HTTP_LISTENER.to_owned()],
        options: ConfigOptions {
            retry: Some(RetrySpec {
                max_attempts: 2,
                initial: RETRY_BACKOFF,
                multiplier: 1,
                max: RETRY_BACKOFF,
                jitter: Jitter::None,
                max_redeliveries: Some(1),
                prefer_different_responder: Some(false),
            }),
            ..ConfigOptions::default()
        },
        ..Extra::default()
    };
    // No contract is pushed here: the remote rig pushes them itself, and a cluster that held them already would
    // not show that it does.
    Ok(Cluster::start(cluster_options).await?)
}

/// Runs the harness on a fresh cluster for `names`, `runs` times each, and answers what it printed.
async fn run_harness(names: &[&str], runs: usize) -> Result<Ran, Box<dyn Error>> {
    let cluster = cluster_as_the_bench_environment_configures_it().await?;
    let harness = harness_binary().await?;
    let resets = cluster.dir().join("resets.txt");

    let mut command = Command::new(&harness);
    command.arg("remote");
    let mut ops_urls = Vec::new();
    for index in 0..NODES {
        let node = cluster.node(index);
        let http = node
            .listener_endpoint("bench-web", "http")
            .ok_or("a node took no port for the HTTP Listener")?;
        ops_urls.push(node.ops_url());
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
        .args(["--runs", &runs.to_string()])
        .args(["--calls", "100"])
        .args(["--watch-connections", "4"])
        .args(["--connections", "30"])
        .env("BENCH_CLIENT_SECRET", CLIENT_SECRET)
        .env("BENCH_CONTROL_TOKEN", cluster.admin_token()?)
        .env("BENCH_BACKEND_URL", cluster.redis.url())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    for name in names {
        command.args(["--only", name]);
    }

    let ran = tokio::time::timeout(RUN_BOUND, command.output())
        .await
        .map_err(|_elapsed| format!("the remote rig took longer than {RUN_BOUND:?}"))??;
    let stdout = String::from_utf8_lossy(&ran.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&ran.stderr).into_owned();
    assert!(
        ran.status.success(),
        "the harness ended with {}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        ran.status
    );
    Ok(Ran {
        stdout,
        resets: std::fs::read_to_string(&resets)?,
        ops_urls,
    })
}

fn lines_containing<'a>(text: &'a str, needle: &str) -> Vec<&'a str> {
    text.lines().filter(|line| line.contains(needle)).collect()
}

fn once(stdout: &str, needle: &str) {
    assert_eq!(
        lines_containing(stdout, needle).len(),
        1,
        "{needle}\n{stdout}"
    );
}

/// The lines of the table that begin with `row`: the per-node lines beneath it name the same row.
fn table_lines_of<'a>(text: &'a str, row: &str) -> Vec<&'a str> {
    text.lines().filter(|line| line.starts_with(row)).collect()
}

fn runs_of(name: &str, runs: usize) -> usize {
    if matches!(name, "connections" | "stream-window") {
        1
    } else {
        runs
    }
}

/// What every run of the harness shows, whatever it measured: the version check of every node, every run of every
/// benchmark asked for and none failed, one reset for each benchmark and none for each run, the Backend read around
/// every run, and no reading of a node's process.
fn assert_measured_everything(ran: &Ran, names: &[&str], runs: usize) {
    let stdout = &ran.stdout;
    for ops in &ran.ops_urls {
        let announced = lines_containing(stdout, &format!("node {ops} announces version"));
        assert_eq!(announced.len(), 1, "{ops}\n{stdout}");
        assert!(
            announced.iter().all(|line| line.ends_with(": supported")),
            "{announced:?}"
        );
    }
    for name in names {
        let runs = runs_of(name, runs);
        for run in 1..=runs {
            once(stdout, &format!("[redis] {name}, run {run} of {runs} ..."));
            once(stdout, &format!("valkey over {name} run {run}:"));
        }
    }
    assert!(!stdout.contains("not measured"), "{stdout}");
    assert!(!stdout.contains("not in every run"), "{stdout}");
    assert_eq!(ran.resets.lines().count(), names.len(), "{}", ran.resets);
    once(
        stdout,
        "node process: not read, the remote rig started no node",
    );
    assert!(!stdout.contains("node CPU per call"), "{stdout}");
}

#[tokio::test]
async fn the_remote_rig_measures_the_benchmarks_served_by_the_nodes_on_a_cluster_it_did_not_start()
-> Test {
    let names = [
        "unary",
        "storm",
        "http",
        "watch",
        "retry",
        "connections",
        "streams",
        "stream-window",
    ];
    let ran = run_harness(&names, 2).await?;
    assert_measured_everything(&ran, &names, 2);
    for row in [
        "[redis] unary call, 1 in flight",
        "[redis] http call, 64 in flight",
        "[redis] call watch open, 1 parties",
        "[redis] plain call to the retried op",
    ] {
        assert_eq!(
            table_lines_of(&ran.stdout, row).len(),
            1,
            "{row}\n{}",
            ran.stdout
        );
    }
    assert_eq!(
        table_lines_of(&ran.stdout, "[redis] unary call, 64 in flight").len(),
        2,
        "the `unary` and the `storm` benchmarks each tell it\n{}",
        ran.stdout
    );
    assert_eq!(
        lines_containing(
            &ran.stdout,
            &format!("per node, over {NODES} nodes: [redis] unary call, 1 in flight: ")
        )
        .len(),
        1,
        "{}",
        ran.stdout
    );
    let held = 30 * NODES;
    once(
        &ran.stdout,
        &format!("connections cross-check over {NODES} nodes: held {held}, /metrics {held}: agree"),
    );
    Ok(())
}

#[tokio::test]
async fn the_remote_rig_measures_the_backend_port_in_process_on_the_backend_it_was_given_claims_and_branch_reads()
-> Test {
    let names = ["claim", "branches"];
    let ran = run_harness(&names, 1).await?;
    assert_measured_everything(&ran, &names, 1);
    for row in [
        "[redis] claim under 0 skipped invocations",
        "[redis] branch read, 2 branches, none ended",
    ] {
        assert_eq!(
            table_lines_of(&ran.stdout, row).len(),
            1,
            "{row}\n{}",
            ran.stdout
        );
    }
    Ok(())
}

#[tokio::test]
async fn the_remote_rig_measures_the_backend_port_in_process_on_the_backend_it_was_given_waiters_and_the_herd()
-> Test {
    let names = ["waiters", "herd"];
    let ran = run_harness(&names, 1).await?;
    assert_measured_everything(&ran, &names, 1);
    Ok(())
}
