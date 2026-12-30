//! The `connections` benchmark of the local rig: what the node's process holds is read from its `/proc`, which the
//! remote rig cannot see and does not reach. The holders and their results are `held_connections`'s, shared with it.

use std::io::Write as _;

use ostrel_bench::connections::{
    BATCH, HELD_CALL_TIMEOUT, Held, TOKEN_LIFE, batches, classify, limits_line,
    open_files_of_limits, resident_bytes_of_status, responder_capacities, tally, token_refresh_due,
};
use ostrel_bench::decomposition::{CpuMicros, ThreadStat, micros_of_ticks, ticks_per_second};
use ostrel_bench::held_load::{HELD_LOAD_VARIABLE, held_load, held_load_line};
use ostrel_bench::refusal::Refused;
use ostrel_contract_fixtures::billing_contract::Invoices;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_gateway_proto::ostrel::gateway::v1::CallHeader;

use crate::held_connections::{HELD_GATE, Holder, Token, open_batch, results};
use crate::rig::{BenchError, LocalRig, Rig as _};

/// Connections to the node of `rig` up to `asked`, one held call on each, and what the node's process then holds.
/// The Responders that serve the calls together give a credit to every one, so that no call ends for want of one.
/// The memory of the node is read with every call held at the gate; then the gate is released, and a call counts as
/// held exactly when its own stream delivers the `OK` result on the connection it was opened on. The Responder the
/// rig started for every benchmark serves held calls too, so its gate is released with the others.
pub(crate) async fn connections(
    rig: &LocalRig,
    rig_responder: &mut ResponderProcess,
    asked: usize,
) -> Result<Held, BenchError> {
    let pid = rig.node_pid()?;
    let harness_limits = open_files_of_limits(&std::fs::read_to_string("/proc/self/limits")?)?;
    let node_limits =
        open_files_of_limits(&std::fs::read_to_string(format!("/proc/{pid}/limits"))?)?;
    writeln!(
        std::io::stdout(),
        "{}",
        limits_line(harness_limits, node_limits, pid)
    )?;
    let mut responders = Vec::new();
    for capacity in responder_capacities(asked) {
        responders.push(rig.responder("bench", capacity).await?);
    }
    let template = CallHeader {
        op: Invoices::ISSUE.to_owned(),
        timeout: Some(HELD_CALL_TIMEOUT.try_into()?),
        ..CallHeader::default()
    };
    let mut token = fetch_token(rig).await?;
    let resident_before_bytes = resident_of(pid)?;
    let mut holders: Vec<Holder> = Vec::with_capacity(asked);
    let mut bound = None;
    for batch in batches(asked, BATCH) {
        if token_refresh_due(token.fetched.elapsed(), TOKEN_LIFE) {
            token = fetch_token(rig).await?;
        }
        for opened in open_batch(&token, batch, &template).await? {
            match opened {
                Ok(holder) => holders.push(holder),
                Err(refused) if bound.is_none() => bound = Some(bound_of(pid, &refused)?),
                Err(_later) => {}
            }
        }
        if bound.is_some() {
            break;
        }
    }
    let resident_bytes = resident_of(pid)?;
    let opened = holders.len();
    let stats = rig.redis_infos("stats").await?;
    if !stats.is_empty() {
        let channels = channels_of(&stats);
        drop(writeln!(
            std::io::stdout(),
            "redis pubsub channels with every call held: {channels} for {opened} held calls"
        ));
    }
    if let Some(load) = held_load(std::env::var(HELD_LOAD_VARIABLE).ok().as_deref())? {
        let before = cpu_of(pid)?;
        crate::benches::calls_in_flight(
            rig,
            load.calls,
            load.in_flight,
            crate::benches::plain_order,
        )
        .await?;
        let used = cpu_of(pid)?.since(before)?;
        writeln!(
            std::io::stdout(),
            "{}",
            held_load_line(opened, load, used.user, used.system)
        )?;
    }
    rig_responder.release(HELD_GATE).await?;
    for responder in &mut responders {
        responder.release(HELD_GATE).await?;
    }
    let verdicts = results(holders).await?;
    drop(responders);
    let told = tally(&verdicts);
    Ok(Held {
        asked,
        opened,
        held: told.held,
        lost: told.lost,
        unconfirmed: told.unconfirmed,
        resident_before_bytes,
        resident_bytes,
        bound,
    })
}

/// The pub/sub channels the shards hold in all, or `unknown` when a report does not say.
fn channels_of(reports: &[String]) -> String {
    let counts: Option<Vec<u64>> = reports
        .iter()
        .map(|stats| {
            stats
                .lines()
                .find_map(|line| line.strip_prefix("pubsub_channels:"))
                .and_then(|count| count.trim().parse().ok())
        })
        .collect();
    counts.map_or_else(
        || "unknown".to_owned(),
        |counts| counts.iter().sum::<u64>().to_string(),
    )
}

/// What the node process has used so far, in microseconds.
fn cpu_of(pid: u32) -> Result<CpuMicros, BenchError> {
    let stat = ThreadStat::parse(&std::fs::read_to_string(format!("/proc/{pid}/stat"))?)?;
    Ok(micros_of_ticks(stat.ticks, ticks_per_second()?)?)
}

/// The resident memory of the node process now.
fn resident_of(pid: u32) -> Result<u64, BenchError> {
    Ok(resident_bytes_of_status(&std::fs::read_to_string(
        format!("/proc/{pid}/status"),
    )?)?)
}

/// A token for the node of `rig`, taken once for every connection of the benchmark.
async fn fetch_token(rig: &LocalRig) -> Result<Token, BenchError> {
    let (endpoint, value) = rig.endpoint_and_token().await?;
    Ok(Token::of(endpoint, value))
}

fn bound_of(pid: u32, refused: &Refused) -> Result<ostrel_bench::connections::Bound, BenchError> {
    let open = u64::try_from(std::fs::read_dir(format!("/proc/{pid}/fd"))?.count())?;
    let limits = std::fs::read_to_string(format!("/proc/{pid}/limits"))?;
    let soft = open_files_of_limits(&limits)?.soft;
    Ok(classify(refused, open, soft))
}
