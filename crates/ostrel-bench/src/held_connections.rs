//! The connections benchmark: connections to one node, each holding one call open, until the count asked for or
//! the first refusal. Every connection presents one access token, fetched once, so the token endpoint's rate
//! limit never bounds the count.

use std::time::Duration;

use ostrel_bench::connections::{
    Held, StreamRead, Verdict, classify, open_files_of_limits, resident_bytes_of_status,
    responder_capacities, steps, tally, verdict_of,
};
use ostrel_bench::refusal::{Refused, refusal_of};
use ostrel_e2e::raw_client::{RawClient, RawError, RawStream, call_header};
use ostrel_e2e::wait::GRACE;
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::ostrel::gateway::v1::{
    InvokeClientFrame, InvokeServerFrame, OutcomeCode, invoke_client_frame, invoke_server_frame,
};
use ostrel_testkit::billing_contract::{Invoices, pb as billing};
use prost::Message as _;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::rig::{BenchError, Rig};

/// The gate every held call waits at: the Responders release it after the memory of the node was read.
const HELD_GATE: &str = "held";

/// How long the results of the released calls are waited for, all together, before the streams that have said
/// nothing are told as unconfirmed. It is a failure bound: a node completing twenty thousand calls takes well
/// under it.
const RESULT_WAIT: Duration = Duration::from_mins(10);

struct Holder {
    client: RawClient,
    call: RawStream<InvokeClientFrame, InvokeServerFrame>,
}

/// Connections to the node of `rig` up to `asked`, one held call on each, and what the node's process then holds.
/// The Responders that serve the calls together give a credit to every one, so that no call ends for want of one.
/// The memory of the node is read with every call held at the gate; then the gate is released, and a call counts as
/// held exactly when its own stream delivers the `OK` result on the connection it was opened on.
pub(crate) async fn connections(rig: &Rig, asked: usize) -> Result<Held, BenchError> {
    let pid = rig.node_pid()?;
    let mut responders = Vec::new();
    for capacity in responder_capacities(asked) {
        responders.push(rig.responder("bench", capacity).await?);
    }
    let (endpoint, token) = rig.endpoint_and_token().await?;
    let mut holders: Vec<Holder> = Vec::with_capacity(asked);
    let mut bound = None;
    'steps: for target in steps(asked) {
        while holders.len() < target {
            match open_one(&endpoint, &token, holders.len()).await {
                Ok(holder) => holders.push(holder),
                Err(refused) => {
                    bound = Some(bound_of(pid, &refused)?);
                    break 'steps;
                }
            }
        }
    }
    let status = std::fs::read_to_string(format!("/proc/{pid}/status"))?;
    let opened = holders.len();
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
        resident_bytes: resident_bytes_of_status(&status)?,
        bound,
    })
}

/// What each held call's own stream delivers, all read together within one bound.
async fn results(holders: Vec<Holder>) -> Result<Vec<Verdict>, BenchError> {
    let deadline = Instant::now() + RESULT_WAIT;
    let mut reading = JoinSet::new();
    for mut holder in holders {
        reading.spawn(async move {
            let read = tokio::time::timeout_at(deadline, read_result(&mut holder.call))
                .await
                .unwrap_or(StreamRead::Silent);
            drop(holder.client);
            verdict_of(&read)
        });
    }
    let mut verdicts = Vec::new();
    while let Some(done) = reading.join_next().await {
        verdicts.push(done?);
    }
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

async fn open_one(endpoint: &str, token: &str, index: usize) -> Result<Holder, Refused> {
    let client = RawClient::with_token(endpoint, token).map_err(|error| refusal_of(&error))?;
    let order = Behaviour::Gate(HELD_GATE.to_owned()).order_id(&format!("held-{index}"));
    let mut call = client.invoke();
    call.send(InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(call_header(
            Invoices::ISSUE,
            billing::IssueRequest { order_id: order }.encode_to_vec(),
        ))),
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
