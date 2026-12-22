//! The connections benchmark: connections to one node, each holding one call open, until the count asked for or
//! the first refusal. Every connection presents one access token, fetched once, so the token endpoint's rate
//! limit never bounds the count.

use std::io::Write as _;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant as Clock};

use ostrel_bench::connections::{
    BATCH, HELD_CALL_TIMEOUT, Held, StreamRead, TOKEN_LIFE, Verdict, arrivals_line, batches,
    classify, limits_line, open_files_of_limits, resident_bytes_of_status, responder_capacities,
    tally, token_refresh_due, verdict_of,
};
use ostrel_bench::refusal::{Refused, refusal_of};
use ostrel_contract_fixtures::billing_contract::{Invoices, pb as billing};
use ostrel_e2e::raw_client::{RawClient, RawError, RawStream};
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::GRACE;
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallHeader, InvokeClientFrame, InvokeServerFrame, OutcomeCode, invoke_client_frame,
    invoke_server_frame,
};
use prost::Message as _;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::rig::{BenchError, LocalRig, Rig as _};

/// The gate every held call waits at: the Responders release it after the memory of the node was read.
pub(crate) const HELD_GATE: &str = "held";

/// How long the results of the released calls are waited for, all together, before the streams that have said
/// nothing are told as unconfirmed. It is a failure bound, long enough that a node which completes the calls
/// slowly is told apart from one that never does.
const RESULT_WAIT: Duration = Duration::from_mins(40);

/// How often the results delivered so far are told while the released calls are waited for.
const ARRIVALS_EVERY: Duration = Duration::from_secs(15);

pub(crate) struct Holder {
    client: RawClient,
    call: RawStream<InvokeClientFrame, InvokeServerFrame>,
}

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
    let mut token = Token::fetch(rig).await?;
    let resident_before_bytes = resident_of(pid)?;
    let mut holders: Vec<Holder> = Vec::with_capacity(asked);
    let mut bound = None;
    for batch in batches(asked, BATCH) {
        if token_refresh_due(token.fetched.elapsed(), TOKEN_LIFE) {
            token = Token::fetch(rig).await?;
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
    if let Some(stats) = rig.redis_info("stats").await? {
        let channels = stats
            .lines()
            .find_map(|line| line.strip_prefix("pubsub_channels:"))
            .map_or("unknown", str::trim);
        drop(writeln!(
            std::io::stdout(),
            "redis pubsub channels with every call held: {channels} for {opened} held calls"
        ));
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

/// The resident memory of the node process now.
fn resident_of(pid: u32) -> Result<u64, BenchError> {
    Ok(resident_bytes_of_status(&std::fs::read_to_string(
        format!("/proc/{pid}/status"),
    )?)?)
}

/// What each held call's own stream delivers, all read together within one bound.
pub(crate) async fn results(holders: Vec<Holder>) -> Result<Vec<Verdict>, BenchError> {
    let released = Instant::now();
    let deadline = released + RESULT_WAIT;
    let asked = holders.len();
    let delivered = Arc::new(AtomicUsize::new(0));
    let telling = tokio::spawn({
        let delivered = Arc::clone(&delivered);
        async move {
            let mut every = tokio::time::interval(ARRIVALS_EVERY);
            loop {
                every.tick().await;
                let line =
                    arrivals_line(released.elapsed(), delivered.load(Ordering::Relaxed), asked);
                drop(writeln!(std::io::stdout(), "{line}"));
            }
        }
    });
    let mut reading = JoinSet::new();
    for mut holder in holders {
        let delivered = Arc::clone(&delivered);
        reading.spawn(async move {
            let read = tokio::time::timeout_at(deadline, read_result(&mut holder.call))
                .await
                .unwrap_or(StreamRead::Silent);
            drop(holder.client);
            if matches!(read, StreamRead::Final(_)) {
                delivered.fetch_add(1, Ordering::Relaxed);
            }
            verdict_of(&read)
        });
    }
    let mut verdicts = Vec::new();
    while let Some(done) = reading.join_next().await {
        verdicts.push(done?);
    }
    telling.abort();
    let line = arrivals_line(released.elapsed(), delivered.load(Ordering::Relaxed), asked);
    drop(writeln!(std::io::stdout(), "last result in: {line}"));
    Ok(verdicts)
}

/// The result a held call's stream delivers, skipping the frames that are not one.
async fn read_result(call: &mut RawStream<InvokeClientFrame, InvokeServerFrame>) -> StreamRead {
    loop {
        match call.next(RESULT_WAIT).await {
            Ok(Some(frame)) => {
                if let Some(invoke_server_frame::Frame::Final(done)) = frame.frame {
                    let code = done
                        .outcome
                        .and_then(|outcome| OutcomeCode::try_from(outcome.code).ok())
                        .unwrap_or(OutcomeCode::Unspecified);
                    return StreamRead::Final(code);
                }
            }
            Ok(None) => return StreamRead::Closed,
            Err(RawError::Stalled(_)) => return StreamRead::Silent,
            Err(error) => return StreamRead::Failed(error.to_string()),
        }
    }
}

/// The endpoint of the node and the access token the connections present, with the time it was fetched on the
/// harness's clock.
pub(crate) struct Token {
    pub(crate) endpoint: String,
    pub(crate) value: String,
    pub(crate) fetched: Clock,
}

impl Token {
    pub(crate) fn of(endpoint: String, value: String) -> Self {
        Self {
            endpoint,
            value,
            fetched: Clock::now(),
        }
    }

    async fn fetch(rig: &LocalRig) -> Result<Self, BenchError> {
        let (endpoint, value) = rig.endpoint_and_token().await?;
        Ok(Self {
            endpoint,
            value,
            fetched: Clock::now(),
        })
    }
}

/// The calls of the connections `batch` opened together, in the order of their indices.
pub(crate) async fn open_batch(
    token: &Token,
    batch: Range<usize>,
    template: &CallHeader,
) -> Result<Vec<Result<Holder, Refused>>, BenchError> {
    let mut opening = JoinSet::new();
    for index in batch {
        let endpoint = token.endpoint.clone();
        let value = token.value.clone();
        let template = template.clone();
        opening.spawn(async move { (index, open_one(&endpoint, &value, index, template).await) });
    }
    let mut opened = Vec::new();
    while let Some(done) = opening.join_next().await {
        opened.push(done?);
    }
    opened.sort_by_key(|(index, _outcome)| *index);
    Ok(opened
        .into_iter()
        .map(|(_index, outcome)| outcome)
        .collect())
}

async fn open_one(
    endpoint: &str,
    token: &str,
    index: usize,
    template: CallHeader,
) -> Result<Holder, Refused> {
    let client = RawClient::with_token(endpoint, token).map_err(|error| refusal_of(&error))?;
    let order = Behaviour::Gate(HELD_GATE.to_owned()).order_id(&format!("held-{index}"));
    let header = CallHeader {
        payload: Some(billing::IssueRequest { order_id: order }.encode_to_vec()),
        ..template
    };
    let mut call = client.invoke();
    call.send(InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(header)),
    })
    .await
    .map_err(|error| refusal_of(&error))?;
    loop {
        match call.next(GRACE).await.map_err(|error| refusal_of(&error))? {
            Some(frame) => match frame.frame {
                Some(invoke_server_frame::Frame::Accepted(_)) => {
                    return Ok(Holder { client, call });
                }
                Some(invoke_server_frame::Frame::Keepalive(_)) => {}
                other => {
                    return Err(Refused {
                        os_error: None,
                        unauthenticated: false,
                        text: format!("the call answered {other:?} before it was accepted"),
                    });
                }
            },
            None => {
                return Err(Refused {
                    os_error: None,
                    unauthenticated: false,
                    text: "the call stream ended before it was accepted".to_owned(),
                });
            }
        }
    }
}

fn bound_of(pid: u32, refused: &Refused) -> Result<ostrel_bench::connections::Bound, BenchError> {
    let open = u64::try_from(std::fs::read_dir(format!("/proc/{pid}/fd"))?.count())?;
    let limits = std::fs::read_to_string(format!("/proc/{pid}/limits"))?;
    let soft = open_files_of_limits(&limits)?.soft;
    Ok(classify(refused, open, soft))
}
