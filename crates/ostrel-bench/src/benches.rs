//! The benchmarks: each drives a rig with real calls over the SDK and answers rows of the table.

use std::io::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ostrel_bench::command_stats::CommandStats;
use ostrel_bench::decomposition::ticks_per_second;
use ostrel_bench::valkey_reading::Reading;
use ostrel_contract_fixtures::billing_contract::{Invoices, pb as billing};
use ostrel_contract_fixtures::example_contract::{self, Orders};
use ostrel_e2e::config_options::RetrySpec;
use ostrel_e2e::wait::GRACE;
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::ostrel::Jitter;
use ostrel_sdk::{Attachment, Call, CallTimeout, Client, Completion};
use prost::Message as _;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::rig::{BenchError, NodeProcess, Rig};
use ostrel_bench::samples::{Row, summarize};

const CALL_TIMEOUT: Duration = Duration::from_mins(5);
const WARM_UP_CALLS: usize = 50;
const CALLS_IN_FLIGHT: usize = 64;
/// More than the calls in flight, so that no call waits for a credit.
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
    let before = rig.backend_reading().await?;
    let postgres_before = rig.postgres_reading().await?;
    let measured = section.await?;
    let valkey = match (before, rig.backend_reading().await?) {
        (Some(before), Some(after)) => Some((before, after)),
        _unread => None,
    };
    let postgres = match (postgres_before, rig.postgres_reading().await?) {
        (Some(before), Some(after)) => Some((before, after)),
        _unread => None,
    };
    for line in readings_told(row, valkey, postgres)? {
        writeln!(std::io::stdout(), "{line}")?;
    }
    Ok(measured)
}

/// The lines told beside `row` for what each Backend's reading found over the window: none for a Backend the rig did
/// not read.
fn readings_told(
    row: &str,
    valkey: Option<(Reading, Reading)>,
    postgres: Option<(
        ostrel_bench::postgres_reading::Reading,
        ostrel_bench::postgres_reading::Reading,
    )>,
) -> Result<Vec<String>, BenchError> {
    let mut told = Vec::new();
    if let Some((before, after)) = valkey {
        told.push(after.since(&before)?.line(row));
    }
    if let Some((before, after)) = postgres {
        told.push(after.since(&before)?.line(row));
    }
    Ok(told)
}

/// Unary calls to a Responder that answers at once: one at a time for the latency a call adds, then with
/// [`CALLS_IN_FLIGHT`] in flight for the rate a node sustains.
pub(crate) async fn unary(rig: &impl Rig, calls: usize) -> Result<Vec<Row>, BenchError> {
    warm_up_every_node(rig).await?;
    let dispatches_before = dispatches_of(rig).await?;
    let (one_at_a_time, serial_took) = windowed(rig, "unary call, 1 in flight", async {
        let began = Instant::now();
        let mut one_at_a_time = Vec::with_capacity(calls);
        for call in 0..calls {
            let order = Behaviour::Answer.order_id(&format!("serial-{call}"));
            one_at_a_time.push(timed(rig.client_for(call), issue_call(&order)?).await?);
        }
        Ok((one_at_a_time, began.elapsed()))
    })
    .await?;
    if let (Some(before), Some(after)) = (dispatches_before, dispatches_of(rig).await?) {
        report_dispatches("1 in flight", before, after)?;
    }
    Ok(vec![
        summarize("unary call, 1 in flight", &one_at_a_time, Some(serial_took))?
            .spread_over_nodes(),
        windowed(rig, "unary call, 64 in flight", calls_in_flight(rig, calls)).await?,
    ])
}

/// The second half of [`unary`] alone: [`CALLS_IN_FLIGHT`] calls in flight and none before them, so that a profile of
/// the node is a profile of that load.
pub(crate) async fn storm(rig: &impl Rig, calls: usize) -> Result<Vec<Row>, BenchError> {
    warm_up_every_node(rig).await?;
    Ok(vec![
        windowed(rig, "unary call, 64 in flight", calls_in_flight(rig, calls)).await?,
    ])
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
        let per_second = u128::from(ticks_per_second()?);
        let tenths = u128::from(cpu_ticks) * 10_000_000 / (per_second * u128::try_from(calls)?);
        writeln!(
            std::io::stdout(),
            "node CPU per call over HTTP: {}.{} us ({cpu_ticks} ticks of {per_second} a second over {calls} calls)",
            tenths / 10,
            tenths % 10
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

async fn calls_in_flight(rig: &impl Rig, calls: usize) -> Result<Row, BenchError> {
    let in_flight = Arc::new(Semaphore::new(CALLS_IN_FLIGHT));
    let mut tasks = JoinSet::new();
    let counters_before = rig.redis_command_stats().await?;
    let dispatches_before = dispatches_of(rig).await?;
    let began = Instant::now();
    for call in 0..calls {
        let permit = Arc::clone(&in_flight).acquire_owned().await?;
        let client = rig.client_for(call).clone();
        let order = Behaviour::Answer.order_id(&format!("storm-{call}"));
        tasks.spawn(async move {
            let _permit = permit;
            timed(&client, issue_call(&order)?).await
        });
    }
    let mut stormed = Vec::with_capacity(calls);
    while let Some(done) = tasks.join_next().await {
        stormed.push(done??);
    }
    let storm_took = began.elapsed();
    if let (Some(before), Some(after)) = (counters_before, rig.redis_command_stats().await?) {
        report_commands(&before, &after, storm_took)?;
    }
    if let (Some(before), Some(after)) = (dispatches_before, dispatches_of(rig).await?) {
        report_dispatches("64 in flight", before, after)?;
    }
    Ok(summarize(
        &format!("unary call, {CALLS_IN_FLIGHT} in flight"),
        &stormed,
        Some(storm_took),
    )?
    .spread_over_nodes())
}

/// Parties waiting on one call that a Responder holds at a gate: how long each took to attach, and how long
/// after the gate was released each was answered. The parties share `callers` between them, one connection each
/// in turn, as an HTTP/2 connection carries a bounded number of concurrent streams.
pub(crate) async fn watches(
    client: &Client,
    callers: &[Client],
    responder: &mut ostrel_e2e::responder_process::ResponderProcess,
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

#[cfg(test)]
#[path = "benches_test.rs"]
mod benches_test;
