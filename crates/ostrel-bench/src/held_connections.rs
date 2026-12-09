//! The connections benchmark: connections to one node, each holding one call open, until the count asked for or
//! the first refusal. Every connection presents one access token, fetched once, so the token endpoint's rate
//! limit never bounds the count.

use std::error::Error;

use ostrel_bench::connections::{
    Held, classify, open_files_of_limits, resident_bytes_of_status, steps,
};
use ostrel_e2e::raw_client::{RawClient, RawStream, call_header};
use ostrel_e2e::wait::GRACE;
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::ostrel::gateway::v1::{
    InvokeClientFrame, InvokeServerFrame, invoke_client_frame, invoke_server_frame,
};
use ostrel_testkit::billing_contract::{Invoices, pb as billing};
use prost::Message as _;

use crate::rig::{BenchError, Rig};

struct Refused {
    os_error: Option<i32>,
    text: String,
}

type HeldCall = (RawClient, RawStream<InvokeClientFrame, InvokeServerFrame>);

/// Connections to the node of `rig` up to `asked`, one held call on each, and what the node's process then holds.
pub(crate) async fn connections(rig: &Rig, asked: usize) -> Result<Held, BenchError> {
    let pid = rig.node_pid()?;
    let (endpoint, token) = rig.endpoint_and_token().await?;
    let mut holders: Vec<HeldCall> = Vec::with_capacity(asked);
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
    Ok(Held {
        asked,
        held: holders.len(),
        resident_bytes: resident_bytes_of_status(&status)?,
        bound,
    })
}

async fn open_one(endpoint: &str, token: &str, index: usize) -> Result<HeldCall, Refused> {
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
                Some(invoke_server_frame::Frame::Accepted(_)) => return Ok((client, call)),
                Some(invoke_server_frame::Frame::Keepalive(_)) => {}
                other => {
                    return Err(Refused {
                        os_error: None,
                        text: format!("the call answered {other:?} before it was accepted"),
                    });
                }
            },
            None => {
                return Err(Refused {
                    os_error: None,
                    text: "the call stream ended before it was accepted".to_owned(),
                });
            }
        }
    }
}

fn refusal_of(error: &(dyn Error + 'static)) -> Refused {
    let mut os_error = None;
    let mut chain = Some(error);
    while let Some(link) = chain {
        os_error = os_error.or_else(|| {
            link.downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::raw_os_error)
        });
        chain = link.source();
    }
    Refused {
        os_error,
        text: error.to_string(),
    }
}

fn bound_of(pid: u32, refused: &Refused) -> Result<ostrel_bench::connections::Bound, BenchError> {
    let open = u64::try_from(std::fs::read_dir(format!("/proc/{pid}/fd"))?.count())?;
    let limits = std::fs::read_to_string(format!("/proc/{pid}/limits"))?;
    let soft = open_files_of_limits(&limits)?.soft;
    Ok(classify(refused.os_error, &refused.text, open, soft))
}
