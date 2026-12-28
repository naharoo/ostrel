//! `just bench`: measures real nodes over the SDK, prints a table, and asserts no number.

use std::io::Write as _;
use std::process::ExitCode;

use ostrel_bench::affinity;
use ostrel_bench::args::{Backends, Options};
use ostrel_bench::connections::{HELD_CALL_TIMEOUT, Held, capacity_line};
use ostrel_bench::cpu_plan::{self, QuotaReading, Sharing, quota_reading_of};
use ostrel_bench::postgres;
use ostrel_bench::profile;
use ostrel_bench::samples::{Aggregate, Row, aggregate, by_name};
use ostrel_bench::selection::{runs_in_process, runs_once, to_run};
use ostrel_bench::table::{progress_line, render_runs, run_notes};
use ostrel_bench::unlink_command;

mod benches;
mod claim_costs;
mod cloud;
mod costs;
mod decompose;
mod held_connections;
mod herd;
mod keyspace;
mod local_connections;
use keyspace::Keyspace;
mod remote_connections;
mod remote_rig;
mod remote_run;
mod rig;
mod stream_benches;
mod waiter_pass;

use rig::{Backend, BenchError, LocalRig, NODE_CPUS, Rig as _, Settings};

const WATCH_PARTIES: [usize; 3] = [1, 100, 1_000];

/// What one run of one benchmark measured.
enum Measured {
    Rows(Vec<Row>),
    Held(Held),
    Told(Vec<String>),
}

#[tokio::main]
async fn main() -> ExitCode {
    match Box::pin(run()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            drop(writeln!(std::io::stderr(), "bench failed: {error}"));
            ExitCode::FAILURE
        }
    }
}

/// The CPUs of the nodes, and the load generator moved off them where the machine has CPUs enough.
fn plan_cpus() -> Result<cpu_plan::CpuPlan, BenchError> {
    let status = std::fs::read_to_string("/proc/self/status")?;
    let available = affinity::allowed_of_status(&status)?;
    let plan = cpu_plan::plan(&available, 1, NODE_CPUS)?;
    if plan.sharing == Sharing::None {
        let pid = std::process::id();
        affinity::pin(pid, &plan.load_generator)?;
        affinity::confirm(pid, &plan.load_generator)?;
    }
    Ok(plan)
}

/// The header of the plan, with what the container's CPU quota says where it is not known to cover the plan.
fn cpu_header(plan: &cpu_plan::CpuPlan) -> Result<String, BenchError> {
    let text = match std::fs::read_to_string("/sys/fs/cgroup/cpu.max") {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let quota: QuotaReading = quota_reading_of(text.as_deref())?;
    Ok(match plan.quota_note(&quota) {
        Some(note) => format!("{}\n{note}", plan.header()),
        None => plan.header(),
    })
}

/// `header` with the line each row behind a pooler says how often its nodes poll the Backend on.
fn header_with_polls(header: String, backends: &[Backend], options: &Options) -> String {
    backends
        .iter()
        .filter_map(|&backend| rig::poll_note(backend, options))
        .fold(header, |header, note| format!("{header}\n{note}"))
}

/// Why a benchmark is not run on `backend`, if it is not.
fn skipped(backend: Backend, name: &str) -> Option<&'static str> {
    if matches!(backend, Backend::Postgres(_)) {
        return postgres::skipped(name);
    }
    match (backend, name) {
        (Backend::Memory, "retry") => Some("a memory node takes no retry policy"),
        (Backend::Memory, in_process) if runs_in_process(in_process) => {
            Some("it is measured on Redis and Postgres, where a claim and a read cost round trips")
        }
        (Backend::Memory, "slow-backend") => {
            Some("a latency is put on the link to Redis or Postgres")
        }
        (Backend::Memory, "decomposition") => Some("it counts what Redis ran and used"),
        (Backend::Memory, "http") => Some("a dev node has no HTTP Listener to add"),
        _else => None,
    }
}

/// The runs of one benchmark, or the words of the run that failed.
enum Runs {
    Rows(Vec<Vec<Row>>),
    Held(Vec<Held>),
    Told(Vec<Vec<String>>),
    Failed(String),
}

async fn runs_of(
    backend: Backend,
    name: &str,
    options: &Options,
    node_cpus: &[usize],
) -> Result<Runs, BenchError> {
    let mut out = std::io::stdout();
    let mut rows = Vec::new();
    let mut held = Vec::new();
    let mut told = Vec::new();
    let runs = if runs_once(name) { 1 } else { options.runs };
    for run in 1..=runs {
        writeln!(out, "{}", progress_line(backend.name(), name, run, runs))?;
        out.flush()?;
        match measure(backend, name, options, node_cpus, run).await {
            Ok(Measured::Rows(measured)) => rows.push(measured),
            Ok(Measured::Held(measured)) => held.push(measured),
            Ok(Measured::Told(measured)) => told.push(measured),
            Err(error) => {
                return Ok(Runs::Failed(format!(
                    "[{}] {name}: not measured, run {run} failed: {error}",
                    backend.name()
                )));
            }
        }
    }
    Ok(match name {
        "connections" => Runs::Held(held),
        "decomposition" | "stream-window" => Runs::Told(told),
        _else => Runs::Rows(rows),
    })
}

/// One row of spreads for each row every run has; a row some run lacks is named and not shown.
fn aggregates(backend: Backend, runs: &[Vec<Row>]) -> Result<Vec<Aggregate>, BenchError> {
    let mut out = std::io::stdout();
    let mut aggregated = Vec::new();
    for (name, rows) in by_name(runs) {
        if rows.len() != runs.len() {
            writeln!(
                out,
                "[{}] {name}: not in every run, not shown",
                backend.name()
            )?;
            continue;
        }
        let of_runs: Vec<Row> = rows
            .into_iter()
            .map(|row| Row {
                name: format!("[{}] {}", backend.name(), row.name),
                ..row
            })
            .collect();
        match aggregate(&of_runs) {
            Ok(row) => aggregated.push(row),
            Err(error) => writeln!(out, "[{}] {name}: not shown: {error}", backend.name())?,
        }
    }
    Ok(aggregated)
}

async fn run() -> Result<(), BenchError> {
    let mut arguments = std::env::args().skip(1).peekable();
    if arguments.next_if(|first| first == "unlink").is_some() {
        let line = unlink_command::run(arguments, &|name| std::env::var(name).ok()).await?;
        writeln!(std::io::stdout(), "{line}")?;
        return Ok(());
    }
    let binaries = std::env::current_exe()?
        .parent()
        .map(std::path::Path::to_path_buf)
        .ok_or("the harness has no directory")?;
    let options = Options::parse_with_env(std::env::args().skip(1), &binaries, &|name| {
        std::env::var(name).ok()
    })?;
    if let Some(input) = &options.remote {
        return Box::pin(remote_run::run(&options, input)).await;
    }
    if let Some(directory) = &options.profile {
        std::fs::create_dir_all(directory)?;
    }
    let plan = plan_cpus()?;
    let node_cpus = plan.nodes.first().cloned().unwrap_or_default();
    let backends: &[Backend] = match options.backends {
        Backends::Redis => &[Backend::Redis],
        Backends::Memory => &[Backend::Memory],
        Backends::Postgres(rig) => &[Backend::Postgres(rig)],
        Backends::Both => &[Backend::Redis, Backend::Memory],
        Backends::All(rig) => &[Backend::Memory, Backend::Redis, Backend::Postgres(rig)],
    };
    let mut out = std::io::stdout();
    let header = header_with_polls(cpu_header(&plan)?, backends, &options);
    writeln!(out, "{header}")?;
    let mut rows: Vec<Aggregate> = Vec::new();
    let mut closing_lines: Vec<String> = Vec::new();
    for &asked in backends {
        let mut bypass_told = false;
        for name in to_run(&options.only) {
            let backend = asked.measured_by(name);
            if let (false, true, Some(note)) = (
                bypass_told,
                runs_in_process(name),
                rig::in_process_note(asked),
            ) {
                writeln!(out, "{note}")?;
                bypass_told = true;
            }
            if let Some(reason) = skipped(backend, name) {
                writeln!(out, "[{}] {name}: skipped, {reason}", backend.name())?;
                continue;
            }
            match runs_of(backend, name, &options, &node_cpus).await? {
                Runs::Rows(runs) => rows.extend(aggregates(backend, &runs)?),
                Runs::Held(runs) => {
                    closing_lines.extend(
                        runs.iter()
                            .map(|held| format!("[{}] {}", backend.name(), capacity_line(held))),
                    );
                }
                Runs::Told(runs) => {
                    closing_lines.extend(runs.into_iter().flatten());
                }
                Runs::Failed(words) => writeln!(out, "{words}")?,
            }
        }
    }
    let notes = run_notes(&header, options.runs);
    writeln!(out, "\n{}", render_runs(&notes, &rows))?;
    for line in closing_lines {
        writeln!(out, "{line}")?;
    }
    Ok(())
}

/// The benchmarks that call the Backend port in process against a Backend of their own, and no node.
async fn in_process_costs(
    backend: Backend,
    name: &str,
    running: &[usize],
) -> Result<Vec<Row>, BenchError> {
    match backend {
        Backend::Postgres(rig) => {
            let stack = ostrel_e2e::postgres::PostgresStack::start_with(
                ostrel_e2e::postgres::Route::Direct,
                ostrel_e2e::postgres::ServerSettings {
                    limits: Some(rig::POSTGRES_LIMITS),
                    config: Some(postgres::SERVER_CONFIG.to_owned()),
                    durability: rig.durability,
                },
            )
            .await?;
            in_process_costs_on(Keyspace::local_postgres(&stack), name, running).await
        }
        Backend::Redis | Backend::Memory => {
            let redis = rig::start_in_process_redis().await?;
            writeln!(std::io::stdout(), "{}", rig::engine_line_of(&redis).await?)?;
            in_process_costs_on(Keyspace::local(redis.url()), name, running).await
        }
    }
}

/// The benchmarks that call the Backend port in process, against the Backend at `url`.
async fn in_process_costs_on(
    keys: Keyspace<'_>,
    name: &str,
    running: &[usize],
) -> Result<Vec<Row>, BenchError> {
    let rows = match name {
        "claim" => costs::claim_under_a_queue(keys).await,
        "claim-cost" => claim_costs::claim_cost(keys, running).await,
        "members-share" => claim_costs::members_share(keys).await,
        "revision-sweep" => costs::revision_sweeps(keys).await,
        "branches" => costs::branch_reads(keys).await,
        "waiters" => {
            writeln!(
                std::io::stdout(),
                "lease a waiter pass renews: {:?}",
                waiter_pass::lease()
            )?;
            waiter_pass::waiter_passes(keys).await
        }
        _herd => herd::queue_wake_herd(keys).await,
    }?;
    Ok(rows)
}

/// The engine, its version and the limits the rig's Backend container runs under, told once for a rig.
async fn tell_the_backend(rig: &LocalRig) -> Result<(), BenchError> {
    let mut out = std::io::stdout();
    if let Some(line) = rig.engine_line().await? {
        writeln!(out, "{line}")?;
    }
    if let Some(limits) = rig.redis_limits().await? {
        writeln!(out, "redis cgroup (cpu.max, memory.max): {limits}")?;
    }
    let more = rig.more_shard_limit_lines().await?;
    if !more.is_empty() {
        writeln!(out, "redis shards: {}", more.len() + 1)?;
        for (index, limits) in more.iter().enumerate() {
            writeln!(
                out,
                "redis shard {} cgroup (cpu.max, memory.max): {limits}",
                index + 1
            )?;
        }
    }
    if let Some(limits) = rig.postgres_limits().await? {
        writeln!(out, "postgres cgroup (cpu.max, memory.max): {limits}")?;
    }
    Ok(())
}

async fn measure(
    backend: Backend,
    name: &str,
    options: &Options,
    node_cpus: &[usize],
    run: usize,
) -> Result<Measured, BenchError> {
    let first_run = run == 1;
    if runs_in_process(name) {
        return Ok(Measured::Rows(
            in_process_costs(backend, name, &options.running_attempts).await?,
        ));
    }
    if name == "decomposition" {
        if options.shards > 1 {
            return Err(
                "`decomposition` reads one Backend server: it is not run on several shards".into(),
            );
        }
        return Ok(Measured::Told(
            decompose::decomposition(backend, options, node_cpus, options.calls).await?,
        ));
    }
    let settings = Settings {
        retry: (name == "retry").then(benches::retry_policy),
        op_timeout: (name == "connections").then_some(HELD_CALL_TIMEOUT),
        http: name == "http",
        connections: (name == "connections").then_some(options.connections),
        profile: options
            .profile
            .as_deref()
            .map(|directory| profile::file_of(directory, backend.name(), name, run)),
    };
    let profiled = settings.profile.is_some();
    let mut rig = LocalRig::start(backend, options, settings, node_cpus).await?;
    if first_run {
        tell_the_backend(&rig).await?;
    }
    let mut responder = if matches!(name, "streams" | "stream-window" | "slow-backend") {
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
        "unary" => {
            let responders: Vec<&ostrel_e2e::responder_process::ResponderProcess> =
                std::iter::once(&responder)
                    .chain(&more_responders)
                    .collect();
            Measured::Rows(benches::unary(&rig, options.calls, &responders).await?)
        }
        "storm" => Measured::Rows(benches::storm(&rig, options.calls).await?),
        "http" => Measured::Rows(benches::http(&rig, options.calls).await?),
        "streams" => Measured::Rows(stream_benches::streams(&rig).await?),
        "slow-backend" => Measured::Rows(stream_benches::behind_saturated_streams(&rig).await?),
        "stream-window" => {
            Measured::Told(vec![stream_benches::slow_consumer(&rig, backend).await?])
        }
        "connections" => Measured::Held(
            local_connections::connections(&rig, &mut responder, options.connections).await?,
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
                    backend.name()
                )?;
            }
            Measured::Rows(rows)
        }
        _retry => Measured::Rows(benches::retry(rig.client()).await?),
    };
    rig.confirm_limit()?;
    if profiled {
        rig.stop().await?;
    }
    drop(more_responders);
    Ok(measured)
}
