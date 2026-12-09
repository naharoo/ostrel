//! Where the time of unary calls goes on Redis: the CPU of the node, thread by thread, the CPU of Redis and the
//! commands it ran while a window of calls was in flight, told per call.

use std::sync::Arc;
use std::time::Instant;

use ostrel_bench::command_stats::CommandStats;
use ostrel_bench::decomposition::{
    CpuMicros, CpuTicks, ThreadStat, Window, cpu_by_thread_name, micros_of_ticks, parse_redis_cpu,
    parse_redis_reads, reads_line, thread_report, threads_of, ticks_per_second,
};
use ostrel_e2e::warehouse::Behaviour;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::benches::{issue_call, timed};
use crate::rig::{BenchError, NODE_CPUS, Rig};

const WARM_UP_CALLS: usize = 50;
const IN_FLIGHT: [usize; 2] = [1, 64];

/// What the node, Redis and its commands had used when a window began or ended.
struct Reading {
    node: CpuTicks,
    threads: Vec<(u32, ThreadStat)>,
    redis: CpuMicros,
    commands: CommandStats,
    reads: u64,
}

/// The readings of a window are taken as near to its edges as the node's own are: Redis's first, then the node's.
async fn read_before(rig: &Rig, pid: u32) -> Result<Reading, BenchError> {
    let (redis, commands, reads) = redis_reading(rig).await?;
    let (node, threads) = node_reading(pid)?;
    Ok(Reading {
        node,
        threads,
        redis,
        commands,
        reads,
    })
}

async fn read_after(rig: &Rig, pid: u32) -> Result<Reading, BenchError> {
    let (node, threads) = node_reading(pid)?;
    let (redis, commands, reads) = redis_reading(rig).await?;
    Ok(Reading {
        node,
        threads,
        redis,
        commands,
        reads,
    })
}

async fn redis_reading(rig: &Rig) -> Result<(CpuMicros, CommandStats, u64), BenchError> {
    let cpu = rig
        .redis_info("cpu")
        .await?
        .ok_or("the decomposition needs a node on Redis")?;
    let commands = rig
        .redis_command_stats()
        .await?
        .ok_or("the decomposition needs a node on Redis")?;
    let stats = rig
        .redis_info("stats")
        .await?
        .ok_or("the decomposition needs a node on Redis")?;
    Ok((parse_redis_cpu(&cpu)?, commands, parse_redis_reads(&stats)?))
}

fn node_reading(pid: u32) -> Result<(CpuTicks, Vec<(u32, ThreadStat)>), BenchError> {
    let process = ThreadStat::parse(&std::fs::read_to_string(format!("/proc/{pid}/stat"))?)?;
    Ok((process.ticks, threads_of(pid)?))
}

/// `calls` unary calls with `in_flight` of them in flight, and the lines that tell what they cost.
async fn window(rig: &Rig, in_flight: usize, calls: usize) -> Result<Vec<String>, BenchError> {
    let pid = rig.node_pid()?;
    let per_second = ticks_per_second()?;
    let permits = Arc::new(Semaphore::new(in_flight));
    let mut tasks = JoinSet::new();
    let before = read_before(rig, pid).await?;
    let began = Instant::now();
    for call in 0..calls {
        let permit = Arc::clone(&permits).acquire_owned().await?;
        let client = rig.client.clone();
        let order = Behaviour::Answer.order_id(&format!("decomposition-{in_flight}-{call}"));
        tasks.spawn(async move {
            let _permit = permit;
            timed(&client, issue_call(&order)?).await
        });
    }
    while let Some(done) = tasks.join_next().await {
        done??;
    }
    let wall = began.elapsed();
    let after = read_after(rig, pid).await?;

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
    lines.extend(thread_report(&threads, window.calls, wall)?);
    Ok(lines)
}

/// One window of calls one at a time and one at 64 in flight, after a warm-up.
pub(crate) async fn decomposition(rig: &Rig, calls: usize) -> Result<Vec<String>, BenchError> {
    for call in 0..WARM_UP_CALLS {
        timed(
            &rig.client,
            issue_call(&Behaviour::Answer.order_id(&format!("warm-{call}")))?,
        )
        .await?;
    }
    let mut lines = Vec::new();
    for in_flight in IN_FLIGHT {
        lines.extend(window(rig, in_flight, calls).await?);
    }
    Ok(lines)
}
