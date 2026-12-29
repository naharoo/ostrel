//! The benchmarks: each drives a rig with real calls over the SDK and answers rows of the table.

use std::io::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ostrel_bench::added_latency::{UNARY_IN_FLIGHT, names};
use ostrel_bench::command_stats::CommandStats;
use ostrel_bench::decomposition::ticks_per_second;
use ostrel_bench::per_call::node_cpu_line;
use ostrel_bench::saturation::saturation_line;
use ostrel_bench::unary_rows::{Loaded, unary_rows};
use ostrel_bench::window_lines::{NodeCpu, window_lines};
use ostrel_contract_fixtures::billing_contract::{Invoices, pb as billing};
use ostrel_contract_fixtures::example_contract::{self, Orders};
use ostrel_e2e::config_options::RetrySpec;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::GRACE;
use ostrel_e2e::warehouse::{Behaviour, timed_order_id};
use ostrel_gateway_proto::ostrel::Jitter;
use ostrel_sdk::{Attachment, Call, CallTimeout, Client, Completion};
use prost::Message as _;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::rig::{BenchError, NODE_CPUS, NodeProcess, Rig};
use ostrel_bench::samples::{Row, summarize};

const CALL_TIMEOUT: Duration = Duration::from_mins(5);
const WARM_UP_CALLS: usize = 50;
const CALLS_IN_FLIGHT: usize = 64;
/// At least the most calls in flight of any benchmark, so that no call waits for a credit.
pub(crate) const RESPONDER_CAPACITY: u32 = 256;

/// The backoff of the retry benchmark, which no jitter moves.
pub(crate) const RETRY_BACKOFF: Duration = Duration::from_millis(500);
const RETRY_CALLS: usize = 30;

/// The retry the nodes of the retry benchmark apply: one retry after a fixed backoff.
pub(crate) fn retry_policy() -> RetrySpec {
    RetrySpec {
        max_attempts: 2,
        initial: RETRY_BACKOFF,
        multiplier: 1,
        max: RETRY_BACKOFF,
        jitter: Jitter::None,
        max_redeliveries: Some(1),
        prefer_different_responder: Some(false),
    }
}

pub(crate) fn issue_call(order_id: &str) -> Result<Call, BenchError> {
    let request = billing::IssueRequest {
        order_id: order_id.to_owned(),
    };
    Ok(Call::of(Invoices::ISSUE.parse()?, request.encode_to_vec())
        .request_type("acme.billing.v1.IssueRequest".to_owned())
        .timeout(CallTimeout::try_from(CALL_TIMEOUT)?))
}

fn create_call(order_id: &str) -> Result<Call, BenchError> {
    let request = example_contract::pb::CreateOrderRequest {
        order_id: order_id.to_owned(),
        sku: "A-1".to_owned(),
        quantity: 1,
    };
    Ok(Call::of(Orders::CREATE.parse()?, request.encode_to_vec())
        .request_type("acme.orders.v1.CreateOrderRequest".to_owned())
        .timeout(CallTimeout::try_from(CALL_TIMEOUT)?))
}

/// How long `call` took to end, which it must have with a response.
pub(crate) async fn timed(client: &Client, call: Call) -> Result<Duration, BenchError> {
    let began = Instant::now();
    let completion = client.call(call).await;
    let took = began.elapsed();
    match completion {
        Completion::Response(_) => Ok(took),
        other @ (Completion::Declared(_) | Completion::Failed(_)) => {
            Err(format!("a call was expected to answer, and ended {other:?}").into())
        }
    }
}

/// What the Backend used and ran while `section` did, told beside the row it measured as `valkey over <row>` or
/// `postgres over <row>`: a rig that does not read the Backend tells nothing, and one that cannot read it fails the
/// section.
pub(crate) async fn windowed<T>(
    rig: &impl Rig,
    row: &str,
    section: impl Future<Output = Result<T, BenchError>>,
) -> Result<T, BenchError> {
    Box::pin(windowed_over(rig, row, None, section)).await
}

/// As [`windowed`], and for a section of `calls` calls also what each of them cost: the Backend's CPU, commands and
/// scripts, and the CPU of the node where the rig started it.
pub(crate) async fn windowed_over<T>(
    rig: &impl Rig,
    row: &str,
    calls: Option<u64>,
    section: impl Future<Output = Result<T, BenchError>>,
) -> Result<T, BenchError> {
    let before = rig.backend_reading().await?;
    let postgres_before = rig.postgres_reading().await?;
    let process = rig.process()?;
    let cpu_before = match (calls, process) {
        (Some(_), Some(process)) => Some(process.cpu_ticks()?),
        _unread => None,
    };
    let measured = section.await?;
    let valkey = match (before, rig.backend_reading().await?) {
        (Some(before), Some(after)) => Some((before, after)),
        _unread => None,
    };
    let postgres = match (postgres_before, rig.postgres_reading().await?) {
        (Some(before), Some(after)) => Some((before, after)),
        _unread => None,
    };
    let node = match (calls, process, cpu_before) {
        (Some(_), Some(process), Some(before)) => Some(NodeCpu {
            ticks: process.cpu_ticks()?.saturating_sub(before),
            per_second: ticks_per_second()?,
        }),
        _unread => None,
    };
    for line in window_lines(row, calls, valkey.as_ref(), postgres.as_ref(), node)? {
        writeln!(std::io::stdout(), "{line}")?;
    }
    Ok(measured)
}

/// Unary calls to a Responder that answers at once: one at a time for the latency a call adds, then with each of
/// the larger [`UNARY_IN_FLIGHT`] in flight for the rate a node sustains. Beside the row of each, the row of the
/// latency the calls were given by everything but their handlers, from the time each handler reported.
pub(crate) async fn unary(
    rig: &impl Rig,
    calls: usize,
    responders: &[&ResponderProcess],
) -> Result<Vec<Row>, BenchError> {
    warm_up_every_node(rig).await?;
    let dispatches_before = dispatches_of(rig).await?;
    let (serial_name, _serial_added) = names(1);
    let (served_one_at_a_time, serial_took) =
        windowed_over(rig, &serial_name, Some(u64::try_from(calls)?), async {
            let began = Instant::now();
            let mut served = Vec::with_capacity(calls);
            for call in 0..calls {
                let order = timed_order_id(&format!("serial-{call}"));
                let took = timed(rig.client_for(call), issue_call(&order)?).await?;
                served.push((order, took));
            }
            Ok((served, began.elapsed()))
        })
        .await?;
    if let (Some(before), Some(after)) = (dispatches_before, dispatches_of(rig).await?) {
        report_dispatches("1 in flight", before, after)?;
    }
    let mut loaded = Vec::new();
    for in_flight in UNARY_IN_FLIGHT
        .into_iter()
        .filter(|&in_flight| in_flight > 1)
    {
        let (name, _added) = names(in_flight);
        let (row, served) = windowed_over(
            rig,
            &name,
            Some(u64::try_from(calls)?),
            calls_in_flight(rig, calls, in_flight, timed_order_id),
        )
        .await?;
        loaded.push(Loaded {
            in_flight,
            row,
            served,
        });
    }
    let mut reported = Vec::new();
    for responder in responders {
        reported.extend(responder.settled_lines("handled ").await?);
    }
    unary_rows(&served_one_at_a_time, serial_took, loaded, &reported)
}

fn durations_of(served: &[(String, Duration)]) -> Vec<Duration> {
    served.iter().map(|(_order, took)| *took).collect()
}

/// The second half of [`unary`] alone: [`CALLS_IN_FLIGHT`] calls in flight and none before them, so that a profile of
/// the node is a profile of that load.
pub(crate) async fn storm(rig: &impl Rig, calls: usize) -> Result<Vec<Row>, BenchError> {
    warm_up_every_node(rig).await?;
    let (row, _served) = windowed(
        rig,
        &format!("unary call, {CALLS_IN_FLIGHT} in flight"),
        calls_in_flight(rig, calls, CALLS_IN_FLIGHT, plain_order),
    )
    .await?;
    Ok(vec![row])
}

/// The calls of `storm` over an HTTP Listener, with the CPU the node spent for each of them.
pub(crate) async fn http(rig: &impl Rig, calls: usize) -> Result<Vec<Row>, BenchError> {
    let (url, token) = rig.http_endpoint_and_token().await?;
    let http = reqwest::Client::new();
    let call = |order: String| {
        let http = http.clone();
        let (url, token) = (url.clone(), token.clone());
        async move {
            let began = Instant::now();
            let answered = http
                .post(format!("{url}/v1/ops/{}", Invoices::ISSUE))
                .bearer_auth(token)
                .json(&serde_json::json!({ "orderId": order }))
                .send()
                .await?;
            let status = answered.status();
            let _body = answered.bytes().await?;
            if status != reqwest::StatusCode::OK {
                return Err(BenchError::from(format!("a call was answered {status}")));
            }
            Ok(began.elapsed())
        }
    };
    for warm in 0..WARM_UP_CALLS {
        call(Behaviour::Answer.order_id(&format!("http-warm-{warm}"))).await?;
    }
    let process = rig.process()?;
    let cpu_before = process.map(NodeProcess::cpu_ticks).transpose()?;
    let (durations, took) = windowed(rig, "http call, 64 in flight", async {
        let in_flight = Arc::new(Semaphore::new(CALLS_IN_FLIGHT));
        let mut tasks = JoinSet::new();
        let began = Instant::now();
        for number in 0..calls {
            let permit = Arc::clone(&in_flight).acquire_owned().await?;
            let issuing = call(Behaviour::Answer.order_id(&format!("http-{number}")));
            tasks.spawn(async move {
                let _permit = permit;
                issuing.await
            });
        }
        let mut durations = Vec::with_capacity(calls);
        while let Some(done) = tasks.join_next().await {
            durations.push(done??);
        }
        Ok((durations, began.elapsed()))
    })
    .await?;
    if let (Some(process), Some(cpu_before)) = (process, cpu_before) {
        let cpu_ticks = process.cpu_ticks()?.saturating_sub(cpu_before);
        writeln!(
            std::io::stdout(),
            "{}",
            node_cpu_line(
                "HTTP",
                cpu_ticks,
                ticks_per_second()?,
                u64::try_from(calls)?
            )?
        )?;
    }
    Ok(vec![summarize(
        &format!("http call, {CALLS_IN_FLIGHT} in flight"),
        &durations,
        Some(took),
    )?])
}

async fn warm_up_every_node(rig: &impl Rig) -> Result<(), BenchError> {
    for client in rig.clients() {
        warm_up(client).await?;
    }
    Ok(())
}

async fn warm_up(client: &Client) -> Result<(), BenchError> {
    for call in 0..WARM_UP_CALLS {
        timed(
            client,
            issue_call(&Behaviour::Answer.order_id(&format!("warm-{call}")))?,
        )
        .await?;
    }
    Ok(())
}

/// The order id of a call that answers at once and reports nothing.
fn plain_order(tag: &str) -> String {
    Behaviour::Answer.order_id(tag)
}

/// `calls` calls with at most `limit` of them in flight, each with the order id `order_of` makes of its tag: the row
/// of their times, and each call's order with the time it took.
async fn calls_in_flight(
    rig: &impl Rig,
    calls: usize,
    limit: usize,
    order_of: fn(&str) -> String,
) -> Result<(Row, Vec<(String, Duration)>), BenchError> {
    let in_flight = Arc::new(Semaphore::new(limit));
    let mut tasks = JoinSet::new();
    let counters_before = rig.redis_command_stats().await?;
    let dispatches_before = dispatches_of(rig).await?;
    let busy_before = busy_of(rig).await?;
    let began = Instant::now();
    for call in 0..calls {
        let permit = Arc::clone(&in_flight).acquire_owned().await?;
        let client = rig.client_for(call).clone();
        let order = order_of(&format!("storm-{limit}-{call}"));
        tasks.spawn(async move {
            let _permit = permit;
            let took = timed(&client, issue_call(&order)?).await?;
            Ok::<_, BenchError>((order, took))
        });
    }
    let mut stormed = Vec::with_capacity(calls);
    while let Some(done) = tasks.join_next().await {
        stormed.push(done??);
    }
    let storm_took = began.elapsed();
    if let (Some(before), Some(after)) = (busy_before, busy_of(rig).await?) {
        report_saturation(
            &format!("unary call, {limit} in flight"),
            storm_took,
            &before,
            &after,
        )?;
    }
    if let (Some(before), Some(after)) = (counters_before, rig.redis_command_stats().await?) {
        report_commands(&before, &after, storm_took)?;
    }
    if let (Some(before), Some(after)) = (dispatches_before, dispatches_of(rig).await?) {
        report_dispatches(&format!("{limit} in flight"), before, after)?;
    }
    let row = summarize(
        &format!("unary call, {limit} in flight"),
        &durations_of(&stormed),
        Some(storm_took),
    )?
    .spread_over_nodes();
    Ok((row, stormed))
}

/// Parties waiting on one call that a Responder holds at a gate: how long each took to attach, and how long
/// after the gate was released each was answered. The parties share `callers` between them, one connection each
/// in turn, as an HTTP/2 connection carries a bounded number of concurrent streams.
pub(crate) async fn watches(
    client: &Client,
    callers: &[Client],
    responder: &mut ResponderProcess,
    parties: &[usize],
    rows: &mut Vec<Row>,
) -> Result<(), BenchError> {
    for &party_count in parties {
        let gate = format!("watch-{party_count}");
        let order = Behaviour::Gate(gate.clone()).order_id(&format!("watch-{party_count}"));
        let first = match client.start(issue_call(&order)?).await.map_err(|failure| {
            format!("{party_count} parties: the call was not accepted: {failure:?}")
        })? {
            Attachment::Running(handle) => handle,
            Attachment::Ended(completion) => {
                return Err(
                    format!("the call ended before anyone attached: {completion:?}").into(),
                );
            }
        };
        responder
            .event("the handler starting", &format!("started {order}"), GRACE)
            .await?;
        let call_id = first.call_id();

        let mut opening = JoinSet::new();
        for caller in callers.iter().cycle().take(party_count) {
            let client = caller.clone();
            opening.spawn(async move {
                let began = Instant::now();
                let attached = client.attach(call_id, None).await;
                (began.elapsed(), attached)
            });
        }
        let mut open_times = Vec::with_capacity(party_count);
        let mut handles = vec![first];
        while let Some(done) = opening.join_next().await {
            let (took, attached) = done?;
            match attached.map_err(|failure| {
                format!("{party_count} parties: a party could not attach: {failure:?}")
            })? {
                Attachment::Running(handle) => handles.push(handle),
                Attachment::Ended(completion) => {
                    return Err(format!("a party attached to an ended call: {completion:?}").into());
                }
            }
            open_times.push(took);
        }

        let released = Instant::now();
        responder.release(&gate).await?;
        let mut delivering = JoinSet::new();
        for handle in handles {
            delivering.spawn(async move {
                let completion = handle.result().await;
                (released.elapsed(), completion)
            });
        }
        let mut delivery_times = Vec::with_capacity(party_count + 1);
        while let Some(done) = delivering.join_next().await {
            let (took, completion) = done?;
            if !matches!(completion, Completion::Response(_)) {
                return Err(format!("a party was answered {completion:?}").into());
            }
            delivery_times.push(took);
        }
        rows.push(summarize(
            &format!("call watch open, {party_count} parties"),
            &open_times,
            None,
        )?);
        rows.push(summarize(
            &format!("call watch delivery, {party_count} parties"),
            &delivery_times,
            None,
        )?);
    }
    Ok(())
}

/// A call whose first attempt fails and whose retry is due [`RETRY_BACKOFF`] later: what the call took beyond
/// the backoff and one call to the same op that needs no retry.
pub(crate) async fn retry(client: &Client) -> Result<Vec<Row>, BenchError> {
    for call in 0..WARM_UP_CALLS {
        timed(
            client,
            create_call(&Behaviour::Answer.order_id(&format!("warm-{call}")))?,
        )
        .await?;
    }
    let mut plain = Vec::with_capacity(RETRY_CALLS);
    for call in 0..RETRY_CALLS {
        let order = Behaviour::Answer.order_id(&format!("plain-{call}"));
        plain.push(timed(client, create_call(&order)?).await?);
    }
    let baseline = summarize("plain call to the retried op", &plain, None)?;

    let mut overheads = Vec::with_capacity(RETRY_CALLS);
    for call in 0..RETRY_CALLS {
        let order =
            Behaviour::PanicOnFirstAttempt("bench".to_owned()).order_id(&format!("retried-{call}"));
        let took = timed(client, create_call(&order)?).await?;
        overheads.push(took.saturating_sub(RETRY_BACKOFF + baseline.p50));
    }
    Ok(vec![
        baseline,
        summarize(
            "retry: call time - backoff - plain call p50",
            &overheads,
            None,
        )?,
    ])
}

/// The calls the node dispatched for `Invoices/Issue` so far, as it counted them: handed to a Session of its own
/// and queued. A node of a build that does not count them reads `(0, 0)`.
async fn dispatches_of(rig: &impl Rig) -> Result<Option<(f64, f64)>, BenchError> {
    let Some(text) = rig.node_metrics().await? else {
        return Ok(None);
    };
    let samples = ostrel_e2e::metrics::parse(&text);
    let op = [("op", Invoices::ISSUE)];
    Ok(Some((
        ostrel_e2e::metrics::sum(&samples, "ostrel_dispatch_local_total", &op),
        ostrel_e2e::metrics::sum(&samples, "ostrel_dispatch_remote_total", &op),
    )))
}

/// How the calls of the window were dispatched, printed beside the table: the local hit rate of the steering.
fn report_dispatches(load: &str, before: (f64, f64), after: (f64, f64)) -> Result<(), BenchError> {
    let (local, remote) = (after.0 - before.0, after.1 - before.1);
    let total = local + remote;
    let rate = if total > 0.0 {
        local / total * 100.0
    } else {
        0.0
    };
    writeln!(
        std::io::stdout(),
        "dispatches during {load}: {local} local, {remote} remote, hit rate {rate:.1}%"
    )?;
    Ok(())
}

/// The CPU the node's process and each shard server's have used so far, for a rig that started both.
async fn busy_of(rig: &impl Rig) -> Result<Option<(u64, Vec<u64>)>, BenchError> {
    let shards = rig.shard_cpu_micros().await?;
    match (rig.process()?, shards.is_empty()) {
        (Some(process), false) => Ok(Some((process.cpu_ticks()?, shards))),
        _unread => Ok(None),
    }
}

/// Which component the calls of the window kept busiest, printed beside the table.
fn report_saturation(
    row: &str,
    took: Duration,
    before: &(u64, Vec<u64>),
    after: &(u64, Vec<u64>),
) -> Result<(), BenchError> {
    let node = NodeCpu {
        ticks: after.0.saturating_sub(before.0),
        per_second: ticks_per_second()?,
    };
    let shards: Vec<u64> = after
        .1
        .iter()
        .zip(&before.1)
        .map(|(after, before)| after.saturating_sub(*before))
        .collect();
    writeln!(
        std::io::stdout(),
        "{}",
        saturation_line(row, took, node, NODE_CPUS, &shards)?
    )?;
    Ok(())
}

/// What Redis ran while the calls were in flight, printed beside the table: the scripts it ran per second and the
/// time they took in all, as a share of the run.
fn report_commands(
    before: &CommandStats,
    after: &CommandStats,
    took: Duration,
) -> Result<(), BenchError> {
    let between = after.since(before)?;
    let mut out = std::io::stdout();
    for command in ["evalsha", "eval", "publish"] {
        let stat = between.get(command);
        #[expect(
            clippy::cast_precision_loss,
            reason = "counts far below 2^52 are exact as floats"
        )]
        let (per_second, busy) = (
            stat.calls as f64 / took.as_secs_f64(),
            stat.usec as f64 / 1e6 / took.as_secs_f64() * 100.0,
        );
        writeln!(
            out,
            "redis during 64 in flight: {command} {} calls, {per_second:.0}/s, {} us in all ({busy:.1}% of the run)",
            stat.calls, stat.usec
        )?;
    }
    Ok(())
}
