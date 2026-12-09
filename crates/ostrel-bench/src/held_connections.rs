//! The connections benchmark: connections to one node, each holding one call open, until the count asked for or
//! the first refusal. Every connection presents one access token, fetched once, so the token endpoint's rate
//! limit never bounds the count.

use std::time::Duration;

use ostrel_bench::connections::{
    Held, Standing, StreamLook, classify, open_files_of_limits, resident_bytes_of_status,
    responder_capacities, standing_of, steps, tally,
};
use ostrel_bench::refusal::{Refused, refusal_of};
use ostrel_e2e::raw_client::{RawClient, RawError, RawStream, call_header};
use ostrel_e2e::wait::GRACE;
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::ostrel::gateway::v1::{
    CallState, GetCallRequest, InvokeClientFrame, InvokeServerFrame, OutcomeCode,
    invoke_client_frame, invoke_server_frame,
};
use ostrel_testkit::billing_contract::{Invoices, pb as billing};
use prost::Message as _;

use crate::rig::{BenchError, Rig};

struct Holder {
    client: RawClient,
    call: RawStream<InvokeClientFrame, InvokeServerFrame>,
    call_id: String,
}

/// Connections to the node of `rig` up to `asked`, one held call on each, and what the node's process then holds.
/// The Responders that serve the calls together give a credit to every one, so that no call ends for want of one;
/// before the memory is read every call is asked of the node and its stream is looked at, and the calls that are no
/// longer open are told, not counted.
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
    let mut standings = Vec::with_capacity(holders.len());
    for holder in &mut holders {
        standings.push(standing(holder).await);
    }
    let (held, lost) = tally(&standings);
    let status = std::fs::read_to_string(format!("/proc/{pid}/status"))?;
    drop(responders);
    Ok(Held {
        asked,
        opened: holders.len(),
        held,
        lost,
        resident_bytes: resident_bytes_of_status(&status)?,
        bound,
    })
}

async fn standing(holder: &mut Holder) -> Standing {
    let status = holder
        .client
        .get_call(GetCallRequest {
            call_id: holder.call_id.clone(),
            ..GetCallRequest::default()
        })
        .await;
    let status = match status {
        Ok(status) => status,
        Err(error) => return Standing::Ended(format!("the node was asked of the call: {error}")),
    };
    let state = CallState::try_from(status.state).unwrap_or(CallState::Unspecified);
    let outcome = status
        .outcome
        .and_then(|outcome| OutcomeCode::try_from(outcome.code).ok())
        .unwrap_or(OutcomeCode::Unspecified);
    standing_of(state, outcome, &look(&mut holder.call).await)
}

/// What the stream already holds, read without waiting: a frame that ends the call, the end of the stream, or
/// nothing more than keepalives.
async fn look(call: &mut RawStream<InvokeClientFrame, InvokeServerFrame>) -> StreamLook {
    loop {
        match call.next(Duration::ZERO).await {
            Err(RawError::Stalled(_)) => return StreamLook::Open,
            Ok(None) => return StreamLook::Closed,
            Ok(Some(frame)) => {
                if let Some(invoke_server_frame::Frame::Final(done)) = frame.frame {
                    let code = done
                        .outcome
                        .and_then(|outcome| OutcomeCode::try_from(outcome.code).ok())
                        .unwrap_or(OutcomeCode::Unspecified);
                    return StreamLook::Final(code.as_str_name().to_owned());
                }
            }
            Err(error) => return StreamLook::Failed(error.to_string()),
        }
    }
}

async fn open_one(endpoint: &str, token: &str, index: usize) -> Result<Holder, Refused> {
    let client = RawClient::with_token(endpoint, token).map_err(|error| refusal_of(&error))?;
    let order = Behaviour::Gate("held".to_owned()).order_id(&format!("held-{index}"));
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
                Some(invoke_server_frame::Frame::Accepted(accepted)) => {
                    return Ok(Holder {
                        client,
                        call,
                        call_id: accepted.call_id,
                    });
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
