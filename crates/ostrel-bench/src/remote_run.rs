//! `ostrel-bench remote`: each benchmark the remote rig allows, on nodes and a Backend it did not start, after the
//! reset the environment provides. A reset replaces the tasks, and with them the processes and the addresses: so
//! after each one the rig is established anew, on the nodes as they are then.

use std::io::Write as _;
use std::time::Duration;

use ostrel_bench::args::{Backends, Options};
use ostrel_bench::connections::capacity_line;
use ostrel_bench::remote::{ControlAuth, NodeUrls, RemoteInput, resolve, system_lookup, to_run};
use ostrel_bench::remote_reset::{HttpReadiness, ShellReset};
use ostrel_bench::remote_route::{RemoteRoute, route_of};
use ostrel_bench::reset::{Attempt, CadenceError, Fleet, benchmark_runs, establish};
use ostrel_bench::samples::{Aggregate, Row};
use ostrel_bench::selection::runs_once;
use ostrel_bench::table::{per_node_lines, progress_line, render_runs};
use ostrel_e2e::raw_client::RawClient;
use ostrel_sdk::Client;

use crate::benches::windowed;
use crate::cloud::{Access, Cloud};
use crate::keyspace::Keyspace;
use crate::remote_connections;
use crate::remote_rig::{REQUEST_BOUND, RemoteRig, metrics_of};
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

/// The Backend the nodes of the remote rig keep their state in, which labels its rows: Redis unless the run says
/// Postgres.
fn backend_of(options: &Options) -> crate::rig::Backend {
    match options.backends {
        Backends::Postgres(rig) => crate::rig::Backend::Postgres(rig),
        Backends::Redis | Backends::Memory | Backends::Both | Backends::All(_) => {
            crate::rig::Backend::Redis
        }
    }
}

/// Where the in-process benchmarks write on the remote Backend.
fn keyspace_of<'a>(backend: crate::rig::Backend, url: &'a str, prefix: &'a str) -> Keyspace<'a> {
    match backend {
        crate::rig::Backend::Postgres(_) => Keyspace::postgres_under(url, prefix),
        crate::rig::Backend::Redis | crate::rig::Backend::Memory => Keyspace::under(url, prefix),
    }
}

/// What the establishing asks of the real nodes: found again by their name each time, one HTTP client for all asks.
struct Real<'a> {
    input: &'a RemoteInput,
    readiness: HttpReadiness,
    http: reqwest::Client,
}

impl Access for Real<'_> {
    type Caller = Client;

    async fn resolve(&self) -> Result<Vec<NodeUrls>, String> {
        let source = self.input.nodes.clone();
        tokio::task::spawn_blocking(move || resolve(&source, &system_lookup))
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    async fn ready(&self, ops: &str) -> bool {
        self.readiness.until_ready(ops).await.is_ok()
    }

    async fn metrics(&self, ops: &str) -> Result<String, String> {
        metrics_of(&self.http, ops)
            .await
            .map_err(|error| error.to_string())
    }

    async fn control_token(&self, data: &str) -> Result<String, String> {
        match &self.input.control {
            ControlAuth::Token(token) => Ok(token.expose().to_owned()),
            ControlAuth::ClientSecret { id, secret } => {
                RawClient::connect(data, id, secret.expose())
                    .await
                    .map(|raw| raw.token().to_owned())
                    .map_err(|error| error.to_string())
            }
        }
    }

    async fn caller(&self, data: &str) -> Result<Client, String> {
        RemoteRig::caller_of(
            data,
            &self.input.client_id,
            self.input.client_secret.expose(),
        )
        .await
        .map_err(|error| error.to_string())
    }
}

/// The nodes as they are now, as a rig.
struct Fresh<'a> {
    cloud: Cloud<Real<'a>>,
    responder_binary: std::path::PathBuf,
    backend: crate::rig::Backend,
}

impl Fleet for Fresh<'_> {
    type Rig = RemoteRig;

    async fn establish(&self) -> Attempt<RemoteRig> {
        let tried = tokio::time::timeout(ESTABLISH_BOUND, async {
            match self.cloud.try_connect().await {
                Attempt::Ready(connected) => {
                    let rig = RemoteRig::new(
                        self.cloud.access.input,
                        connected,
                        self.responder_binary.clone(),
                        self.cloud.access.http.clone(),
                        self.backend,
                    );
                    match rig.push_contracts().await {
                        Ok(()) => Attempt::Ready(rig),
                        Err(error) => Attempt::NotYet(error.to_string()),
                    }
                }
                Attempt::NotYet(why) => Attempt::NotYet(why),
                Attempt::Refused(why) => Attempt::Refused(why),
            }
        })
        .await;
        tried.unwrap_or_else(|_elapsed| {
            Attempt::NotYet(format!(
                "finding and connecting to the nodes took longer than {ESTABLISH_BOUND:?}"
            ))
        })
    }
}

pub(crate) async fn run(options: &Options, input: &RemoteInput) -> Result<(), BenchError> {
    let http = reqwest::Client::builder()
        .connect_timeout(REQUEST_BOUND)
        .timeout(REQUEST_BOUND)
        .build()?;
    let cloud = Fresh {
        cloud: Cloud {
            access: Real {
                input,
                readiness: HttpReadiness::new(1, Duration::ZERO, READY_ASK_BOUND)?,
                http,
            },
            expected: input.expected_nodes,
        },
        responder_binary: options.responder_binary.clone(),
        backend: backend_of(options),
    };
    let backend = cloud.backend;
    let nodes = input.expected_nodes;
    drop(establish(&cloud, ESTABLISH_ATTEMPTS, ESTABLISH_PACE).await?);
    let mut out = std::io::stdout();
    let header = format!("remote rig: {nodes} nodes");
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
                    progress_line(backend.name(), name, run, runs)
                )?;
                Box::pin(measure(rig, name, options, input, backend)).await
            },
        )
        .await;
        match measured {
            Ok(measured) => collect(backend, measured, &mut rows, &mut closing_lines)?,
            Err(CadenceError::Reset(error)) => {
                return Err(format!("the reset before {name} failed: {error}").into());
            }
            Err(CadenceError::Run { run, error }) => writeln!(
                out,
                "[{}] {name}: not measured, run {run} failed: {error}",
                backend.name()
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
        "valkey over <row>: the Backend's CPU and commands over the timed section of that row, as printed beside each run and not in the table; a label that says `whole section` covers every row of that benchmark and what it started, and is not one row's".to_owned(),
    ];
    writeln!(out, "\n{}", render_runs(&table_notes, &rows))?;
    writeln!(
        out,
        "per node: the rows whose calls entered the {nodes} nodes in turn (`unary`, one in flight and 64) are divided among them as calls entered at each node, not as calls served: with fewer Responders than nodes some are served by another node; `http`, `streams` and `retry` go through the first node and are not divided"
    )?;
    for line in per_node_lines(&rows, nodes) {
        writeln!(out, "{line}")?;
    }
    for line in closing_lines {
        writeln!(out, "{line}")?;
    }
    Ok(())
}

fn collect(
    backend: crate::rig::Backend,
    measured: Vec<Measured>,
    rows: &mut Vec<Aggregate>,
    closing_lines: &mut Vec<String>,
) -> Result<(), BenchError> {
    let mut of_runs: Vec<Vec<Row>> = Vec::new();
    for run in measured {
        match run {
            Measured::Rows(measured) => of_runs.push(measured),
            Measured::Held(held) => {
                closing_lines.push(format!("[{}] {}", backend.name(), capacity_line(&held)));
            }
            Measured::Told(lines) => closing_lines.extend(lines),
        }
    }
    if !of_runs.is_empty() {
        rows.extend(aggregates(backend, &of_runs)?);
    }
    Ok(())
}

/// One run of one benchmark, on the rig a reset established. The Responders are placed from the first node again, so
/// that every run lays them out the same way; each row's Backend window is read where the row is timed.
async fn measure(
    rig: &RemoteRig,
    name: &str,
    options: &Options,
    input: &RemoteInput,
    backend: crate::rig::Backend,
) -> Result<Measured, BenchError> {
    rig.begin_run();
    Box::pin(body(rig, name, options, input, backend)).await
}

/// The label of a Backend window that holds every row of a benchmark and what it started, not one row.
fn whole_section(name: &str) -> String {
    format!("{name} (whole section: all its rows and the Responders it started)")
}

async fn body(
    rig: &RemoteRig,
    name: &str,
    options: &Options,
    input: &RemoteInput,
    backend: crate::rig::Backend,
) -> Result<Measured, BenchError> {
    let route = route_of(name).ok_or_else(|| {
        format!("`{name}` has no route on the remote rig: it is not a benchmark the rig measures")
    })?;
    if route == RemoteRoute::InProcess {
        let label = format!("{name} (whole benchmark, seeding included)");
        return Ok(Measured::Rows(
            Box::pin(windowed(
                rig,
                &label,
                in_process_costs_on(
                    keyspace_of(backend, rig.backend_url(), &input.key_prefix),
                    name,
                    &options.running_attempts,
                ),
            ))
            .await?,
        ));
    }
    let mut responder = if route == RemoteRoute::Streams {
        rig.feed_responder("bench", benches::RESPONDER_CAPACITY)
            .await?
    } else {
        rig.responder("bench", benches::RESPONDER_CAPACITY).await?
    };
    let mut more_responders = Vec::new();
    if matches!(route, RemoteRoute::Unary | RemoteRoute::Storm) {
        for _ in 1..options.responders {
            more_responders.push(rig.responder("bench", benches::RESPONDER_CAPACITY).await?);
        }
    }
    rig.until_quiet().await?;
    let measured = match route {
        RemoteRoute::InProcess => unreachable!("an in-process route returned above"),
        RemoteRoute::Unary => {
            let responders: Vec<&ostrel_e2e::responder_process::ResponderProcess> =
                std::iter::once(&responder).chain(&more_responders).collect();
            Measured::Rows(benches::unary(rig, options.calls, &responders).await?)
        }
        RemoteRoute::Storm => Measured::Rows(benches::storm(rig, options.calls).await?),
        RemoteRoute::Http => Measured::Rows(benches::http(rig, options.calls).await?),
        RemoteRoute::Streams => Measured::Rows(
            windowed(rig, &whole_section(name), stream_benches::streams(rig)).await?,
        ),
        RemoteRoute::Connections => Measured::Told(
            windowed(
                rig,
                "connections (whole section: every Responder started, every connection opened, the gauges settled)",
                remote_connections::connections(rig, &mut responder, options.connections),
            )
            .await?,
        ),
        RemoteRoute::Watch => Measured::Rows(
            windowed(rig, &whole_section(name), async {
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
        RemoteRoute::Retry => Measured::Rows(windowed(rig, &whole_section(name), benches::retry(rig.client())).await?),
    };
    drop(more_responders);
    Ok(measured)
}
