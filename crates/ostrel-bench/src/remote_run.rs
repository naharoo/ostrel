//! `ostrel-bench remote`: each benchmark the remote rig allows, on nodes and a Backend it did not start, after the
//! reset the environment provides.

use std::io::Write as _;
use std::time::Duration;

use ostrel_bench::args::Options;
use ostrel_bench::connections::capacity_line;
use ostrel_bench::remote::{RemoteInput, resolve, system_lookup, to_run};
use ostrel_bench::remote_reset::{HttpReadiness, ShellReset};
use ostrel_bench::reset::{CadenceError, benchmark_runs};
use ostrel_bench::samples::{Aggregate, Row};
use ostrel_bench::selection::runs_once;
use ostrel_bench::table::{per_node_lines, progress_line, render_runs};

use crate::remote_connections;
use crate::remote_rig::RemoteRig;
use crate::rig::{BenchError, Rig as _};
use crate::{Measured, WATCH_PARTIES, aggregates, benches, in_process_costs_on, stream_benches};

/// How many times a node is asked whether it is ready after a reset, and how far apart.
const READY_POLLS: usize = 90;
const READY_PACE: Duration = Duration::from_secs(2);

/// The label of the rows of the remote rig: the Backend the nodes keep their state in.
const BACKEND: crate::rig::Backend = crate::rig::Backend::Redis;

pub(crate) async fn run(options: &Options, input: &RemoteInput) -> Result<(), BenchError> {
    let nodes = resolve(&input.nodes, &system_lookup)?;
    let rig = RemoteRig::connect(input, nodes, options.responder_binary.clone()).await?;
    let mut out = std::io::stdout();
    let header = format!(
        "remote rig: {} nodes: {}",
        rig.node_count(),
        rig.ops_urls().join(", ")
    );
    writeln!(out, "{header}")?;
    writeln!(
        out,
        "node process: not read, the remote rig started no node"
    )?;
    let runner = ShellReset::new(&input.reset_command);
    let readiness = HttpReadiness::new(READY_POLLS, READY_PACE);
    let ops = rig.ops_urls();
    let mut rows: Vec<Aggregate> = Vec::new();
    let mut closing_lines: Vec<String> = Vec::new();
    for name in to_run(&options.only) {
        let runs = if runs_once(name) { 1 } else { options.runs };
        let measured = benchmark_runs(&runner, &readiness, &ops, runs, async |run| {
            if run == 1 {
                rig.push_contracts().await?;
                writeln!(
                    std::io::stdout(),
                    "reset before {name}: done, contracts pushed to every node"
                )?;
            }
            writeln!(
                std::io::stdout(),
                "{}",
                progress_line(BACKEND.name(), name, run, runs)
            )?;
            measure(&rig, name, options, run).await
        })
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
            "runs: {} of each benchmark, which share the cluster one reset left; every number is median [min-max] over them",
            options.runs
        ),
        "connections: measured once, on each node, whatever the runs, as a capacity and not a latency"
            .to_owned(),
    ];
    writeln!(out, "\n{}", render_runs(&table_notes, &rows))?;
    for line in per_node_lines(&rows, rig.node_count()) {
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

/// One run of one benchmark, between two readings of the Backend's own `INFO`: a Backend that cannot be read fails
/// the run, and no row is told with a zero for it.
async fn measure(
    rig: &RemoteRig,
    name: &str,
    options: &Options,
    run: usize,
) -> Result<Measured, BenchError> {
    rig.until_quiet().await?;
    let before = rig.reading().await?;
    let measured = body(rig, name, options).await?;
    let delta = rig.reading().await?.since(&before)?;
    writeln!(
        std::io::stdout(),
        "{}",
        delta.line(&format!("{name} run {run}"))
    )?;
    Ok(measured)
}

async fn body(rig: &RemoteRig, name: &str, options: &Options) -> Result<Measured, BenchError> {
    if matches!(name, "claim" | "branches" | "waiters" | "herd") {
        return Ok(Measured::Rows(
            in_process_costs_on(rig.backend_url(), name).await?,
        ));
    }
    let mut responder = if matches!(name, "streams" | "stream-window") {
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
    let measured = match name {
        "unary" => Measured::Rows(benches::unary(rig, options.calls).await?),
        "storm" => Measured::Rows(benches::storm(rig, options.calls).await?),
        "http" => Measured::Rows(benches::http(rig, options.calls).await?),
        "streams" => Measured::Rows(stream_benches::streams(rig).await?),
        "stream-window" => Measured::Told(vec![
            stream_benches::slow_consumer(rig, BACKEND.name()).await?,
        ]),
        "connections" => Measured::Told(
            remote_connections::connections(rig, &mut responder, options.connections).await?,
        ),
        "watch" => {
            let mut rows = Vec::new();
            let callers = rig.callers(options.watch_connections).await?;
            let measured = benches::watches(
                rig.client(),
                &callers,
                &mut responder,
                &WATCH_PARTIES,
                &mut rows,
            )
            .await;
            if let Err(error) = measured {
                let printed = rows.iter().map(|row| row.name.clone()).collect::<Vec<_>>();
                writeln!(
                    std::io::stdout(),
                    "[{}] watch stopped: {error} (rows before it: {printed:?})",
                    BACKEND.name()
                )?;
            }
            Measured::Rows(rows)
        }
        _retry => Measured::Rows(benches::retry(rig.client()).await?),
    };
    drop(more_responders);
    Ok(measured)
}
