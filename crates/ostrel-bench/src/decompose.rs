//! Where the time of unary calls goes on Redis: the CPU of the node, thread by thread, the CPU of Redis and the
//! commands it ran while a window of calls was in flight, told per call.

use std::sync::Arc;
use std::time::Instant;

use ostrel_bench::args::Options;

use ostrel_bench::command_stats::CommandStats;
use ostrel_bench::decomposition::{
    CpuMicros, CpuTicks, ThreadStat, Window, clients_line, cpu_by_thread_name, headline,
    micros_of_ticks, parse_redis_clients, parse_redis_cpu, parse_redis_reads, reads_line,
    section_of, thread_report, threads_of, ticks_per_second,
};
use ostrel_bench::method_costs::{method_costs, method_lines};
use ostrel_bench::postgres_functions::{FunctionsReading, lines as postgres_lines};
use ostrel_bench::profile;
use ostrel_e2e::warehouse::Behaviour;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::benches::{RESPONDER_CAPACITY, issue_call, timed};
use crate::rig::{Backend, BenchError, LocalRig, NODE_CPUS, Rig as _, Settings};

const WARM_UP_CALLS: usize = 50;
const IN_FLIGHT: [usize; 2] = [1, 64];

/// What the node, Redis and its commands had used when a window began or ended, and when the reading was done.
struct Reading {
    node: CpuTicks,
    threads: Vec<(u32, ThreadStat)>,
    redis: CpuMicros,
    commands: CommandStats,
    reads: u64,
    clients: u64,
    metrics: String,
    done: Instant,
}

/// The readings at a window's edges, always in one order: one `INFO` report of Redis, then the node's `/proc`. The
/// instant is taken when the reading is done, so that the wall time of a window is the span between two readings
/// as the counters of both cover it.
async fn read(rig: &LocalRig, pid: u32) -> Result<Reading, BenchError> {
    let report = rig
        .redis_info("everything")
        .await?
        .ok_or("the decomposition needs a node on Redis")?;
    let section = |name: &str| {
        section_of(&report, name)
            .ok_or_else(|| format!("the INFO report of Redis has no {name} section"))
    };
    let redis = parse_redis_cpu(&section("CPU")?)?;
    let commands = CommandStats::parse(&section("Commandstats")?)?;
    let reads = parse_redis_reads(&section("Stats")?)?;
    let clients = parse_redis_clients(&section("Clients")?)?;
    let (node, threads) = node_reading(pid)?;
    let metrics = rig.node_metrics().await?.unwrap_or_default();
    Ok(Reading {
        node,
        threads,
        redis,
        commands,
        reads,
        clients,
        metrics,
        done: Instant::now(),
    })
}

fn node_reading(pid: u32) -> Result<(CpuTicks, Vec<(u32, ThreadStat)>), BenchError> {
    let process = ThreadStat::parse(&std::fs::read_to_string(format!("/proc/{pid}/stat"))?)?;
    Ok((process.ticks, threads_of(pid)?))
}

/// `calls` unary calls with `in_flight` of them in flight on `rig`, and the lines that tell what they cost. The wall
/// time is the span between the two readings, the second reading's own time included, which the last line tells.
async fn window(rig: &LocalRig, in_flight: usize, calls: usize) -> Result<Vec<String>, BenchError> {
    let pid = rig.node_pid()?;
    let per_second = ticks_per_second()?;
    let permits = Arc::new(Semaphore::new(in_flight));
    let mut tasks = JoinSet::new();
    let before = read(rig, pid).await?;
    for call in 0..calls {
        let permit = Arc::clone(&permits).acquire_owned().await?;
        let client = rig.client().clone();
        let order = Behaviour::Answer.order_id(&format!("decomposition-{in_flight}-{call}"));
        tasks.spawn(async move {
            let _permit = permit;
            timed(&client, issue_call(&order)?).await
        });
    }
    while let Some(done) = tasks.join_next().await {
        done??;
    }
    let reading_began = Instant::now();
    let after = read(rig, pid).await?;
    let reading = after.done.duration_since(reading_began);
    let wall = after.done.duration_since(before.done);

    let node = micros_of_ticks(after.node, per_second)?
        .since(micros_of_ticks(before.node, per_second)?)?;
    let window = Window {
        calls: u64::try_from(calls)?,
        wall,
        node_cpus: NODE_CPUS,
        node,
        redis: after.redis.since(before.redis)?,
        commands: after.commands.since(&before.commands)?,
    };
    let threads = cpu_by_thread_name(&before.threads, &after.threads, per_second)?;
    let mut lines = vec![format!("decomposition on redis, {in_flight} in flight:")];
    lines.push(window.headline(in_flight)?);
    lines.extend(window.report()?);
    let reads = after
        .reads
        .checked_sub(before.reads)
        .ok_or("the reads of Redis went back: it restarted")?;
    lines.push(reads_line(reads, window.calls)?);
    lines.push(clients_line(after.clients));
    lines.extend(method_lines(
        &method_costs(&before.metrics, &after.metrics),
        window.calls,
    ));
    lines.extend(thread_report(&threads, window.calls, wall)?);
    lines.push(format!(
        "the window runs from the end of the first reading to the end of the second, which took {:.1} ms and is inside it",
        reading.as_secs_f64() * 1_000.0
    ));
    Ok(lines)
}

/// What the node and the Postgres had used and counted when a window began or ended.
struct PostgresReading {
    node: CpuTicks,
    threads: Vec<(u32, ThreadStat)>,
    server: ostrel_bench::postgres_reading::Reading,
    functions: FunctionsReading,
    done: Instant,
}

async fn read_postgres(rig: &LocalRig, pid: u32) -> Result<PostgresReading, BenchError> {
    let server = rig
        .postgres_reading()
        .await?
        .ok_or("the decomposition needs a node on Postgres")?;
    let functions = rig
        .postgres_functions()
        .await?
        .ok_or("the decomposition needs a node on Postgres")?;
    let (node, threads) = node_reading(pid)?;
    Ok(PostgresReading {
        node,
        threads,
        server,
        functions,
        done: Instant::now(),
    })
}

/// As [`window`], on Postgres: the node's CPU and threads, the server's CPU and counters, and its functions.
async fn postgres_window(
    rig: &LocalRig,
    in_flight: usize,
    calls: usize,
) -> Result<Vec<String>, BenchError> {
    let pid = rig.node_pid()?;
    let per_second = ticks_per_second()?;
    let permits = Arc::new(Semaphore::new(in_flight));
    let mut tasks = JoinSet::new();
    let before = read_postgres(rig, pid).await?;
    for call in 0..calls {
        let permit = Arc::clone(&permits).acquire_owned().await?;
        let client = rig.client().clone();
        let order = Behaviour::Answer.order_id(&format!("decomposition-{in_flight}-{call}"));
        tasks.spawn(async move {
            let _permit = permit;
            timed(&client, issue_call(&order)?).await
        });
    }
    while let Some(done) = tasks.join_next().await {
        done??;
    }
    let reading_began = Instant::now();
    let after = read_postgres(rig, pid).await?;
    let reading = after.done.duration_since(reading_began);
    let wall = after.done.duration_since(before.done);
    let node = micros_of_ticks(after.node, per_second)?
        .since(micros_of_ticks(before.node, per_second)?)?;
    let calls = u64::try_from(calls)?;
    let threads = cpu_by_thread_name(&before.threads, &after.threads, per_second)?;
    let mut lines = vec![format!("decomposition on postgres, {in_flight} in flight:")];
    lines.push(headline(calls, wall, in_flight)?);
    lines.extend(postgres_lines(
        calls,
        wall,
        node,
        NODE_CPUS,
        &after.server.since(&before.server)?,
        &after.functions.since(&before.functions)?,
    )?);
    lines.extend(thread_report(&threads, calls, wall)?);
    lines.push(format!(
        "the window runs from the end of the first reading to the end of the second, which took {:.1} ms and is inside it",
        reading.as_secs_f64() * 1_000.0
    ));
    Ok(lines)
}

/// One window of calls one at a time and one at 64 in flight, each on a rig of its own, so that the two differ only
/// in the calls in flight, after a warm-up of the same calls.
pub(crate) async fn decomposition(
    backend: Backend,
    options: &Options,
    node_cpus: &[usize],
    calls: usize,
) -> Result<Vec<String>, BenchError> {
    let mut lines = Vec::new();
    for in_flight in IN_FLIGHT {
        let settings = Settings {
            profile: options.profile.as_deref().map(|directory| {
                profile::file_of(
                    directory,
                    backend.name(),
                    &format!("decomposition-{in_flight}"),
                    1,
                )
            }),
            ..Settings::default()
        };
        let profiled = settings.profile.is_some();
        let mut rig = LocalRig::start(backend, options, settings, node_cpus).await?;
        let mut responders = Vec::new();
        for _ in 0..options.responders {
            responders.push(rig.responder("bench", RESPONDER_CAPACITY).await?);
        }
        for call in 0..WARM_UP_CALLS {
            timed(
                rig.client(),
                issue_call(&Behaviour::Answer.order_id(&format!("warm-{call}")))?,
            )
            .await?;
        }
        lines.extend(match backend {
            Backend::Postgres(_) => postgres_window(&rig, in_flight, calls).await?,
            Backend::Redis | Backend::Memory => window(&rig, in_flight, calls).await?,
        });
        rig.confirm_limit()?;
        if profiled {
            rig.stop().await?;
        }
        drop(responders);
    }
    Ok(lines)
}
