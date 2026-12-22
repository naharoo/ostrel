//! The connections benchmark: connections to one node, each holding one call open, until the count asked for or
//! the first refusal. Every connection presents one access token, fetched once, so the token endpoint's rate
//! limit never bounds the count.

use std::io::Write as _;
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant as Clock};

use ostrel_bench::connections::{StreamRead, Verdict, arrivals_line, verdict_of};
use ostrel_bench::refusal::{Refused, refusal_of};
use ostrel_contract_fixtures::billing_contract::pb as billing;
use ostrel_e2e::raw_client::{RawClient, RawError, RawStream};
use ostrel_e2e::wait::GRACE;
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallHeader, InvokeClientFrame, InvokeServerFrame, OutcomeCode, invoke_client_frame,
    invoke_server_frame,
};
use prost::Message as _;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::rig::BenchError;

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
