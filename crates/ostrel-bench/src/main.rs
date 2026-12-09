//! `just bench`: measures real nodes over the SDK, prints a table, and asserts no number.

use std::io::Write as _;
use std::process::ExitCode;

use ostrel_bench::args::{Backends, Options};
use ostrel_bench::samples::Row;
use ostrel_bench::table::render;

mod benches;
mod costs;
mod herd;
mod rig;
mod waiter_pass;

use rig::{Backend, BenchError, Rig};

const WATCH_PARTIES: [usize; 3] = [1, 100, 1_000];

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            drop(writeln!(std::io::stderr(), "bench failed: {error}"));
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), BenchError> {
    let binaries = std::env::current_exe()?
        .parent()
        .map(std::path::Path::to_path_buf)
        .ok_or("the harness has no directory")?;
    let options = Options::parse(std::env::args().skip(1), &binaries)?;
    let backends: &[Backend] = match options.backends {
        Backends::Redis => &[Backend::Redis],
        Backends::Memory => &[Backend::Memory],
        Backends::Both => &[Backend::Redis, Backend::Memory],
    };
    let mut out = std::io::stdout();
    let mut rows: Vec<Row> = Vec::new();
    for &backend in backends {
        for name in [
            "unary", "watch", "retry", "claim", "branches", "waiters", "herd",
        ] {
            if !options.only.is_empty() && !options.only.iter().any(|only| only == name) {
                continue;
            }
            if name == "retry" && backend == Backend::Memory {
                writeln!(
                    out,
                    "[memory] retry: skipped, a memory node takes no retry policy"
                )?;
                continue;
            }
            if matches!(name, "claim" | "branches" | "waiters" | "herd")
                && backend == Backend::Memory
            {
                writeln!(
                    out,
                    "[memory] {name}: skipped, it is measured on Redis, where a claim and a read cost round trips"
                )?;
                continue;
            }
            writeln!(out, "[{}] {name} ...", backend.name())?;
            out.flush()?;
            match measure(backend, name, &options).await {
                Ok(measured) => {
                    let measured: Vec<Row> = measured
                        .into_iter()
                        .map(|row| Row {
                            name: format!("[{}] {}", backend.name(), row.name),
                            ..row
                        })
                        .collect();
                    writeln!(out, "{}", render(&measured))?;
                    rows.extend(measured);
                }
                Err(error) => writeln!(out, "[{}] {name}: not measured: {error}", backend.name())?,
            }
        }
    }
    writeln!(out, "\n{}", render(&rows))?;
    Ok(())
}

async fn measure(backend: Backend, name: &str, options: &Options) -> Result<Vec<Row>, BenchError> {
    if matches!(name, "claim" | "branches" | "waiters" | "herd") {
        let redis = ostrel_e2e::redis::Redis::start_limited(
            ostrel_e2e::redis::Server::Redis,
            Some(rig::REDIS_LIMITS),
        )
        .await?;
        return match name {
            "claim" => costs::claim_under_a_queue(redis.url()).await,
            "branches" => costs::branch_reads(redis.url()).await,
            "waiters" => {
                writeln!(
                    std::io::stdout(),
                    "lease a waiter pass renews: {:?}",
                    waiter_pass::lease()
                )?;
                waiter_pass::waiter_passes(redis.url()).await
            }
            _herd => herd::queue_wake_herd(redis.url()).await,
        };
    }
    let retry = (name == "retry").then(benches::retry_policy);
    let rig = Rig::start(backend, options, retry).await?;
    if let Some(limits) = rig.redis_limits().await? {
        writeln!(
            std::io::stdout(),
            "redis cgroup (cpu.max, memory.max): {limits}"
        )?;
    }
    let mut responder = rig.responder("bench", benches::RESPONDER_CAPACITY).await?;
    match name {
        "unary" => benches::unary(&rig, options.calls).await,
        "watch" => {
            let mut rows = Vec::new();
            let callers = rig.callers(options.watch_connections).await?;
            let measured = benches::watches(
                &rig.client,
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
            Ok(rows)
        }
        _retry => benches::retry(&rig.client).await,
    }
}
