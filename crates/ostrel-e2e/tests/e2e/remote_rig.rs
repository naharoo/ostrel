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
use ostrel_e2e::config_options::{ClientSpec, ConfigOptions, RetrySpec};
use ostrel_e2e::node_config::{CLIENT_ID, CLIENT_SECRET, CLIENT_SECRET_HASH, Extra};
use ostrel_e2e::wait::{GRACE, until};
use ostrel_gateway_proto::ostrel::Jitter;
use tokio::process::Command;

use crate::process_group::Group;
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

/// The prefix the nodes of the test cluster keep their own keys under.
const NODES_OWN_PREFIX: &str = "ostrel:";

/// The keyspace the harness's in-process benchmarks are given, which is not the nodes' own: what the bench
/// environment's `BENCH_HARNESS_KEY_PREFIX` holds.
const HARNESS_KEYSPACE: &str = "bench-remote:";

/// The rule of the bench environment's `bench-runner` user (`runner_rule` of `deploy/bench/aws/valkey.tf`) over the
/// prefix every harness keyspace begins with: the user whose url the harness is given, and which may not touch a
/// key of the nodes. A change to either changes the other.
const RUNNER_RULE: &str = "on ~bench-* &bench-* +@read +@write +@scripting +@pubsub +@connection -@dangerous -script|flush -script|kill -function +info +time +config|get";
const RUNNER_USER: &str = "bench-runner";
const RUNNER_PASSWORD: &str = "runner-password";

/// The client of the bench environment whose secret takes the control token (`--admin-id`).
const ADMIN_CLIENT_ID: &str = "bench-admin";

/// How the harness is given the control token: the one a test issues, or the one the admin client takes with its
/// secret as the bench environment's harness does.
#[derive(Clone, Copy)]
enum Control {
    Token,
    ClientSecret,
}

/// The calls of each of the benchmarks that time them.
const CALLS: usize = 100;

/// What one run of the harness printed and what its reset command wrote.
struct Ran {
    stdout: String,
    resets: String,
    ops_urls: Vec<String>,
    /// Every key the Backend holds when the harness has ended.
    keys: Vec<String>,
}

/// The `ostrel-bench` binary, built with the cargo that runs this test in the profile of the node binary, and the
/// path cargo itself reports for it: a binary left in some directory by an earlier build is never taken.
pub(crate) async fn harness_binary() -> Result<PathBuf, Box<dyn Error>> {
    let profile_dir = Path::new(NODE_BINARY)
        .parent()
        .ok_or("the node binary has no directory")?;
    let profile = profile_dir
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("the profile directory of the node binary has no name")?;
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
            "--message-format",
            "json-render-diagnostics",
            "--target-dir",
        ])
        .arg(target_dir)
        .kill_on_drop(true);
    match profile {
        "debug" => {}
        "release" => {
            build.arg("--release");
        }
        custom => {
            build.args(["--profile", custom]);
        }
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
    String::from_utf8_lossy(&compiled.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|message| message["reason"] == "compiler-artifact")
        .filter(|message| message.pointer("/target/name") == Some(&"ostrel-bench".into()))
        .find_map(|message| message.get("executable")?.as_str().map(PathBuf::from))
        .ok_or_else(|| "cargo reported no executable for ostrel-bench".into())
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
        control_trusts_clients: true,
        ..Extra::default()
    };
    cluster_options.extra.options.clients.push(ClientSpec {
        id: ADMIN_CLIENT_ID.to_owned(),
        secret: Some(CLIENT_SECRET.to_owned()),
        secret_hash: Some(CLIENT_SECRET_HASH.to_owned()),
        federated: false,
        public_key: None,
        labels: Vec::new(),
    });
    // No contract is pushed here: the remote rig pushes them itself, and a cluster that held them already would
    // not show that it does.
    Ok(Cluster::start(cluster_options).await?)
}

/// Runs the harness on a fresh cluster for `names`, `runs` times each, and answers what it printed. Nothing of the
/// harness's process group is left when it returns.
async fn run_harness(names: &[&str], runs: usize, control: Control) -> Result<Ran, Box<dyn Error>> {
    let cluster = cluster_as_the_bench_environment_configures_it().await?;
    let runner_url = cluster
        .redis
        .add_user(RUNNER_USER, RUNNER_PASSWORD, RUNNER_RULE)
        .await?;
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
        .args(["--backend-url-env", "BENCH_BACKEND_URL"])
        .args(["--key-prefix", HARNESS_KEYSPACE])
        .args([
            "--reset-command",
            &format!("echo reset >> '{}'", resets.display()),
        ])
        .args(["--responder-binary", RESPONDER_BINARY])
        .args(["--runs", &runs.to_string()])
        .args(["--calls", &CALLS.to_string()])
        .args(["--responders", &NODES.to_string()])
        .args(["--watch-connections", "4"])
        .args(["--connections", "30"])
        .env("BENCH_CLIENT_SECRET", CLIENT_SECRET)
        .env("BENCH_BACKEND_URL", &runner_url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    match control {
        Control::Token => {
            command
                .args(["--control-token-env", "BENCH_CONTROL_TOKEN"])
                .env("BENCH_CONTROL_TOKEN", cluster.admin_token()?);
        }
        Control::ClientSecret => {
            command
                .args(["--admin-id", ADMIN_CLIENT_ID])
                .args(["--admin-secret-env", "BENCH_ADMIN_SECRET"])
                .env("BENCH_ADMIN_SECRET", CLIENT_SECRET);
        }
    }
    for name in names {
        command.args(["--only", name]);
    }

    let child = command.spawn()?;
    let group = Group::new(child.id().ok_or("the harness has no process id")?);
    let ran = tokio::time::timeout(RUN_BOUND, child.wait_with_output())
        .await
        .map_err(|_elapsed| format!("the remote rig took longer than {RUN_BOUND:?}"))??;
    let stdout = String::from_utf8_lossy(&ran.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&ran.stderr).into_owned();
    assert!(
        ran.status.success(),
        "the harness ended with {}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        ran.status
    );
    until("every process of the harness to be gone", GRACE, || {
        std::future::ready(group.is_gone().then_some(()))
    })
    .await?;
    Ok(Ran {
        stdout,
        keys: cluster.redis.keys("*").await?,
        resets: std::fs::read_to_string(&resets)?,
        ops_urls,
    })
}

fn lines_containing<'a>(text: &'a str, needle: &str) -> Vec<&'a str> {
    text.lines().filter(|line| line.contains(needle)).collect()
}

/// The lines of the table that begin with `row`: the lines beneath it name the same row.
fn table_lines_of<'a>(text: &'a str, row: &str) -> Vec<&'a str> {
    text.lines().filter(|line| line.starts_with(row)).collect()
}

/// The first number of a table cell such as `4.641 [3.031-6.252]`.
fn first_number(cell: &str) -> Option<f64> {
    cell.split_whitespace().next()?.parse().ok()
}

/// Whether a row of the table has a rate: only the rows that time calls over a stretch of time do, the others show
/// `-`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rate {
    Told,
    Untold,
}

/// A line of the table holds figures: samples, a positive median, and the rate cell the row's kind has: for the
/// calls of `unary` and `http` as many samples as calls were made.
fn assert_figures(line: &str, row: &str, rate: Rate) {
    let cells: Vec<&str> = line.split('|').map(str::trim).collect();
    assert_eq!(cells.len(), 7, "{line}");
    let samples: usize = cells.get(2).and_then(|n| n.parse().ok()).unwrap_or(0);
    assert!(samples > 0, "{line}");
    let median = cells.get(3).and_then(|cell| first_number(cell));
    assert!(median.is_some_and(|median| median > 0.0), "{line}");
    let told = cells.get(6).and_then(|cell| first_number(cell));
    match rate {
        Rate::Told => assert!(told.is_some_and(|rate| rate > 0.0), "{line}"),
        Rate::Untold => assert_eq!(cells.get(6), Some(&"-"), "{line}"),
    }
    if row.contains("unary call") || row.contains("http call") {
        assert_eq!(samples, CALLS, "{line}");
    }
}

/// Each row of the table that appears once, and holds the figures its kind does.
fn rows_once(ran: &Ran, rows: &[(&str, Rate)]) {
    for (row, rate) in rows {
        let lines = table_lines_of(&ran.stdout, row);
        assert_eq!(lines.len(), 1, "{row}\n{}", ran.stdout);
        for line in lines {
            assert_figures(line, row, *rate);
        }
    }
}

/// What the in-process benchmarks seeded is under the harness's keyspace, which the bench-runner user may write and
/// the reset reclaims: each benchmark left keys there, and no key of the Backend is outside it but the nodes' own,
/// which the test cluster keeps under the default prefix and which the harness never touched.
fn assert_seeded_under_the_harness_keyspace(ran: &Ran, names: &[&str]) {
    for name in names {
        let seeded = format!("{HARNESS_KEYSPACE}{name}-");
        assert!(
            ran.keys.iter().any(|key| key.starts_with(&seeded)),
            "{name} left no key under {seeded}: {:?}",
            ran.keys
        );
    }
    assert!(
        ran.keys.iter().any(|key| key.starts_with(NODES_OWN_PREFIX)),
        "the nodes hold no key under {NODES_OWN_PREFIX}: {:?}",
        ran.keys
    );
    let outside: Vec<&String> = ran
        .keys
        .iter()
        .filter(|key| !key.starts_with(HARNESS_KEYSPACE) && !key.starts_with(NODES_OWN_PREFIX))
        .collect();
    assert!(
        outside.is_empty(),
        "keys outside both prefixes: {outside:?}"
    );
}

fn runs_of(name: &str, runs: usize) -> usize {
    if name == "connections" { 1 } else { runs }
}

/// What every run of the harness shows, whatever it measured: the version check of every node at the start and
/// after each reset, every run of every benchmark asked for and none failed, one reset for each benchmark and none
/// for each run, and a Backend window beside each row's section.
fn assert_measured_everything(ran: &Ran, names: &[&str], runs: usize, windows: &[(&str, usize)]) {
    let stdout = &ran.stdout;
    for ops in &ran.ops_urls {
        let announced = lines_containing(stdout, &format!("node {ops} announces version"));
        assert_eq!(
            announced.len(),
            names.len() + 1,
            "once at the start and once after each reset: {ops}\n{stdout}"
        );
        assert!(
            announced.iter().all(|line| line.ends_with(": supported")),
            "{announced:?}"
        );
    }
    for name in names {
        let runs = runs_of(name, runs);
        for run in 1..=runs {
            assert_eq!(
                lines_containing(stdout, &format!("[redis] {name}, run {run} of {runs} ...")).len(),
                1,
                "{name} run {run}\n{stdout}"
            );
        }
    }
    for (label, count) in windows {
        assert_eq!(
            lines_containing(stdout, &format!("valkey over {label}: CPU")).len(),
            *count,
            "{label}\n{stdout}"
        );
    }
    assert!(!stdout.contains("not measured"), "{stdout}");
    assert!(!stdout.contains("not in every run"), "{stdout}");
    assert_eq!(ran.resets.lines().count(), names.len(), "{}", ran.resets);
    assert!(!stdout.contains("node CPU per call"), "{stdout}");
}

/// Only the rows whose calls entered the nodes in turn are divided among them: `unary` has one in flight, 64
/// and 256 in flight once each, and `storm` has 64 in flight once more.
fn assert_per_node_lines(stdout: &str) {
    let per_node = lines_containing(stdout, "per node, over 3 nodes: [redis] ");
    for (row, expected) in [
        ("[redis] unary call, 1 in flight: ", 1),
        ("[redis] unary call, 64 in flight: ", 2),
        ("[redis] unary call, 256 in flight: ", 1),
    ] {
        let of_row = per_node.iter().filter(|line| line.contains(row)).count();
        assert_eq!(of_row, expected, "{row}\n{per_node:?}");
    }
    assert_eq!(per_node.len(), 4, "{per_node:?}");
    assert!(
        per_node.iter().all(|line| {
            line.contains("/s entered in all [") && line.contains("/s entered at each [")
        }),
        "{per_node:?}"
    );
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
    ];
    let ran = run_harness(&names, 2, Control::Token).await?;
    assert_measured_everything(
        &ran,
        &names,
        2,
        &[
            ("unary call, 1 in flight", 2),
            ("unary call, 64 in flight", 4),
            ("unary call, 256 in flight", 2),
            ("http call, 64 in flight", 2),
            (
                "watch (whole section: all its rows and the Responders it started)",
                2,
            ),
            (
                "retry (whole section: all its rows and the Responders it started)",
                2,
            ),
            (
                "connections (whole section: every Responder started, every connection opened, the gauges settled)",
                1,
            ),
            (
                "streams (whole section: all its rows and the Responders it started)",
                2,
            ),
        ],
    );
    rows_once(
        &ran,
        &[
            ("[redis] unary call, 1 in flight", Rate::Told),
            ("[redis] unary call, 256 in flight", Rate::Told),
            ("[redis] http call, 64 in flight", Rate::Told),
            ("[redis] call watch open, 1 parties", Rate::Untold),
            ("[redis] call watch delivery, 1000 parties", Rate::Untold),
            ("[redis] plain call to the retried op", Rate::Untold),
            (
                "[redis] request-stream: time between two items read",
                Rate::Told,
            ),
            ("[redis] stream-request: time of one send", Rate::Told),
            (
                "[redis] channel: time between two items read, both ways at once",
                Rate::Told,
            ),
            (
                "[redis] channel: one item sent and answered, 1 in flight",
                Rate::Untold,
            ),
        ],
    );
    let in_flight = "[redis] unary call, 64 in flight";
    let told = table_lines_of(&ran.stdout, in_flight);
    assert_eq!(
        told.len(),
        2,
        "the `unary` and the `storm` benchmarks each tell it\n{}",
        ran.stdout
    );
    for line in told {
        assert_figures(line, in_flight, Rate::Told);
    }
    assert_per_node_lines(&ran.stdout);
    let opened = 30 * NODES;
    assert_eq!(
        lines_containing(
            &ran.stdout,
            &format!(
                "connections cross-check over {NODES} nodes: opened {opened}, /metrics {opened}: agree"
            )
        )
        .len(),
        1,
        "{}",
        ran.stdout
    );
    Ok(())
}

#[tokio::test]
async fn the_remote_rig_measures_the_backend_port_in_process_on_the_backend_it_was_given_claims_and_branch_reads()
-> Test {
    let names = ["claim", "branches"];
    let ran = run_harness(&names, 1, Control::ClientSecret).await?;
    assert_measured_everything(
        &ran,
        &names,
        1,
        &[
            ("claim (whole benchmark, seeding included)", 1),
            ("branches (whole benchmark, seeding included)", 1),
        ],
    );
    assert_seeded_under_the_harness_keyspace(&ran, &["claim", "branches"]);
    rows_once(
        &ran,
        &[
            ("[redis] claim under 0 skipped invocations", Rate::Untold),
            (
                "[redis] claim under 10000 skipped invocations",
                Rate::Untold,
            ),
            ("[redis] branch read, 2 branches, none ended", Rate::Untold),
            (
                "[redis] branch read, 32 branches, 31 ended and unknown",
                Rate::Untold,
            ),
        ],
    );
    Ok(())
}

#[tokio::test]
async fn the_remote_rig_measures_the_backend_port_in_process_on_the_backend_it_was_given_waiters_and_the_herd()
-> Test {
    let names = ["waiters", "herd"];
    let ran = run_harness(&names, 1, Control::Token).await?;
    assert_measured_everything(
        &ran,
        &names,
        1,
        &[
            ("waiters (whole benchmark, seeding included)", 1),
            ("herd (whole benchmark, seeding included)", 1),
        ],
    );
    assert_seeded_under_the_harness_keyspace(&ran, &["waiters", "herd"]);
    rows_once(
        &ran,
        &[
            ("[redis] waiter pass over 100 waiting calls", Rate::Untold),
            ("[redis] waiter pass over 10000 waiting calls", Rate::Untold),
            (
                "[redis] queue wake, 10 registrations: enqueue until claimed",
                Rate::Untold,
            ),
            (
                "[redis] queue wake, 1000 registrations: the claim scripts of the wake, summed",
                Rate::Untold,
            ),
        ],
    );
    Ok(())
}
