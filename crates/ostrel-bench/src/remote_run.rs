//! `ostrel-bench remote`: each benchmark the remote rig allows, on nodes and a Backend it did not start, after the
//! reset the environment provides. A reset replaces the tasks, and with them the processes and the addresses: so
//! after each one the rig is established anew, on the nodes as they are then.

use std::io::Write as _;
use std::time::Duration;

use ostrel_bench::args::Options;
use ostrel_bench::connections::capacity_line;
use ostrel_bench::remote::{RemoteInput, load_is_spread, resolve, system_lookup, to_run};
use ostrel_bench::remote_reset::{HttpReadiness, ShellReset};
use ostrel_bench::reset::{Attempt, CadenceError, Fleet, benchmark_runs, establish};
use ostrel_bench::samples::{Aggregate, Row};
use ostrel_bench::selection::runs_once;
use ostrel_bench::table::{per_node_lines, progress_line, render_runs};

use crate::benches::windowed;
use crate::remote_connections;
use crate::remote_rig::{Established, RemoteRig};
use crate::rig::{BenchError, Rig as _};
use crate::{Measured, WATCH_PARTIES, aggregates, benches, in_process_costs_on, stream_benches};

/// How many times the nodes are looked for after a reset, and how far apart.
const ESTABLISH_ATTEMPTS: usize = 90;
const ESTABLISH_PACE: Duration = Duration::from_secs(2);

/// What one try at finding the nodes, checking them and connecting to them may take altogether.
const ESTABLISH_BOUND: Duration = Duration::from_secs(90);

/// What one ask of a node's `/readyz` may take.
const READY_ASK_BOUND: Duration = Duration::from_secs(5);

/// What the reset command may take: a service taken to zero tasks and back, and a migration between.
const RESET_BOUND: Duration = Duration::from_mins(30);

/// The label of the rows of the remote rig: the Backend the nodes keep their state in.
const BACKEND: crate::rig::Backend = crate::rig::Backend::Redis;

/// The nodes as they are now, found again each time from what the input names.
struct Cloud<'a> {
    input: &'a RemoteInput,
    responder_binary: std::path::PathBuf,
    expected: usize,
    readiness: HttpReadiness,
}

impl Cloud<'_> {
    async fn try_establish(&self) -> Attempt<RemoteRig> {
        let source = self.input.nodes.clone();
        let resolved = tokio::task::spawn_blocking(move || resolve(&source, &system_lookup)).await;
        let nodes = match resolved {
            Ok(Ok(nodes)) => nodes,
            Ok(Err(error)) => return Attempt::NotYet(error.to_string()),
            Err(error) => return Attempt::NotYet(error.to_string()),
        };
        if nodes.len() != self.expected {
            return Attempt::NotYet(format!(
                "{} nodes resolved, {} expected",
                nodes.len(),
                self.expected
            ));
        }
        for node in &nodes {
            if self.readiness.until_ready(&node.ops).await.is_err() {
                return Attempt::NotYet(format!("node {} is not ready", node.ops));
            }
        }
        let rig = match RemoteRig::connect(self.input, nodes, self.responder_binary.clone()).await {
            Ok(Established::Rig(rig)) => rig,
            Ok(Established::Refused(why)) => return Attempt::Refused(why),
            Err(error) => return Attempt::NotYet(error.to_string()),
        };
        match rig.push_contracts().await {
            Ok(()) => Attempt::Ready(*rig),
            Err(error) => Attempt::NotYet(error.to_string()),
        }
    }
}

impl Fleet for Cloud<'_> {
    type Rig = RemoteRig;

    async fn establish(&self) -> Attempt<RemoteRig> {
        match tokio::time::timeout(ESTABLISH_BOUND, self.try_establish()).await {
            Ok(attempt) => attempt,
            Err(_elapsed) => Attempt::NotYet(format!(
                "finding and connecting to the nodes took longer than {ESTABLISH_BOUND:?}"
            )),
        }
    }
}

pub(crate) async fn run(options: &Options, input: &RemoteInput) -> Result<(), BenchError> {
    let first = resolve(&input.nodes, &system_lookup)?;
    let cloud = Cloud {
        input,
        responder_binary: options.responder_binary.clone(),
        expected: first.len(),
        readiness: HttpReadiness::new(1, Duration::ZERO, READY_ASK_BOUND),
    };
    let nodes = cloud.expected;
    let initial = establish(&cloud, ESTABLISH_ATTEMPTS, ESTABLISH_PACE).await?;
    let mut out = std::io::stdout();
    let header = format!(
        "remote rig: {nodes} nodes: {}",
        initial.ops_urls().join(", ")
    );
    drop(initial);
    writeln!(out, "{header}")?;
    writeln!(
        out,
        "node process: not read, the remote rig started no node"
    )?;
    let runner = ShellReset::new(&input.reset_command, RESET_BOUND);
    let mut rows: Vec<Aggregate> = Vec::new();
    let mut closing_lines: Vec<String> = Vec::new();
    for name in to_run(&options.only) {
        let runs = if runs_once(name) { 1 } else { options.runs };
        let measured = benchmark_runs(
            &runner,
            &cloud,
            ESTABLISH_ATTEMPTS,
            ESTABLISH_PACE,
            runs,
            async |rig, run| {
                writeln!(
                    std::io::stdout(),
                    "{}",
                    progress_line(BACKEND.name(), name, run, runs)
                )?;
                Box::pin(measure(rig, name, options)).await
            },
        )
        .await;
        match measured {
            Ok(measured) => collect(name, measured, &mut rows, &mut closing_lines)?,
            Err(CadenceError::Reset(error)) => {
                return Err(format!("the reset before {name} failed: {error}").into());
            }
            Err(CadenceError::Run { run, error }) => writeln!(
                out,
                "[{}] {name}: not measured, run {run} failed: {error}",
                BACKEND.name()
            )?,
        }
    }
    let table_notes = [
        header,
        format!(
            "runs: {} of each benchmark, which share the nodes one reset left; every number is median [min-max] over them",
            options.runs
        ),
        "connections: measured once, on each node, whatever the runs, as a capacity and not a latency"
            .to_owned(),
        "valkey over <row>: the Backend's CPU and commands over the timed section of that row, as printed beside each run; for watch, retry, streams and connections one section holds all their rows".to_owned(),
    ];
    writeln!(out, "\n{}", render_runs(&table_notes, &rows))?;
    writeln!(
        out,
        "per node: only the rows whose calls go through every node are divided among the {nodes} nodes; the others (serial calls, http, streams, watch, retry) go through one"
    )?;
    for line in per_node_lines(&rows, nodes, &load_is_spread) {
        writeln!(out, "{line}")?;
    }
    for line in closing_lines {
        writeln!(out, "{line}")?;
    }
    Ok(())
}

fn collect(
    _name: &str,
    measured: Vec<Measured>,
    rows: &mut Vec<Aggregate>,
    closing_lines: &mut Vec<String>,
) -> Result<(), BenchError> {
    let mut of_runs: Vec<Vec<Row>> = Vec::new();
    for run in measured {
        match run {
            Measured::Rows(measured) => of_runs.push(measured),
            Measured::Held(held) => {
                closing_lines.push(format!("[{}] {}", BACKEND.name(), capacity_line(&held)));
            }
            Measured::Told(lines) => closing_lines.extend(lines),
        }
    }
    if !of_runs.is_empty() {
        rows.extend(aggregates(BACKEND, &of_runs)?);
    }
    Ok(())
}

/// One run of one benchmark, on the rig a reset established. The Responders are placed from the first node again, so
/// that every run lays them out the same way; each row's Backend window is read where the row is timed.
async fn measure(rig: &RemoteRig, name: &str, options: &Options) -> Result<Measured, BenchError> {
    rig.begin_run();
    Box::pin(body(rig, name, options)).await
}

async fn body(rig: &RemoteRig, name: &str, options: &Options) -> Result<Measured, BenchError> {
    if matches!(name, "claim" | "branches" | "waiters" | "herd") {
        let label = format!("{name} (whole benchmark, seeding included)");
        return Ok(Measured::Rows(
            Box::pin(windowed(
                rig,
                &label,
                in_process_costs_on(rig.backend_url(), name),
            ))
            .await?,
        ));
    }
    let mut responder = if name == "streams" {
        rig.feed_responder("bench", benches::RESPONDER_CAPACITY)
            .await?
    } else {
        rig.responder("bench", benches::RESPONDER_CAPACITY).await?
    };
    let mut more_responders = Vec::new();
    if matches!(name, "unary" | "storm") {
        for _ in 1..options.responders {
            more_responders.push(rig.responder("bench", benches::RESPONDER_CAPACITY).await?);
        }
    }
    rig.until_quiet().await?;
    let measured = match name {
        "unary" => Measured::Rows(benches::unary(rig, options.calls).await?),
        "storm" => Measured::Rows(benches::storm(rig, options.calls).await?),
        "http" => Measured::Rows(benches::http(rig, options.calls).await?),
        "streams" => Measured::Rows(windowed(rig, name, stream_benches::streams(rig)).await?),
        "connections" => Measured::Told(
            windowed(
                rig,
                name,
                remote_connections::connections(rig, &mut responder, options.connections),
            )
            .await?,
        ),
        "watch" => Measured::Rows(
            windowed(rig, name, async {
                let mut rows = Vec::new();
                let callers = rig.callers(options.watch_connections).await?;
                benches::watches(
                    rig.client(),
                    &callers,
                    &mut responder,
                    &WATCH_PARTIES,
                    &mut rows,
                )
                .await?;
                Ok(rows)
            })
            .await?,
        ),
        _retry => Measured::Rows(windowed(rig, name, benches::retry(rig.client())).await?),
    };
    drop(more_responders);
    Ok(measured)
}
