//! A responder's Session written by hand: what a scenario needs to open one, register on it and answer for it.

use ostrel_contract_fixtures::billing_contract::{self, Invoices, pb as billing};
use ostrel_contract_fixtures::example_contract::{self, Orders};
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::raw_client::{RawClient, RawStream, hello, hello_listing};
use ostrel_e2e::wait::GRACE;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttemptHeartbeat, AttemptRef, GrantInvocations, Heartbeat, Progress, Register, RegisterFailed,
    Registered, RejectReason as WireReason, Result as WireResult, Resume, SessionClientFrame,
    SessionServerFrame, Welcome, attempt_state, result as wire_result, session_client_frame,
    session_server_frame,
};
use ostrel_sdk::{CallHandle, Client};
use prost::Message as _;

use crate::support::{LONG_CALL, accepted, issue_call};

pub(crate) type Session = RawStream<SessionClientFrame, SessionServerFrame>;

pub(crate) fn frame(frame: session_client_frame::Frame) -> SessionClientFrame {
    SessionClientFrame { frame: Some(frame) }
}

pub(crate) async fn next_frame(
    session: &mut Session,
) -> Result<session_server_frame::Frame, Box<dyn std::error::Error>> {
    loop {
        match session.next(GRACE).await?.and_then(|frame| frame.frame) {
            Some(session_server_frame::Frame::HeartbeatAck(_)) => {}
            Some(other) => return Ok(other),
            None => return Err("the session ended".into()),
        }
    }
}

pub(crate) async fn open(raw: &RawClient) -> Result<Session, Box<dyn std::error::Error>> {
    Ok(open_with_welcome(raw).await?.0)
}

pub(crate) async fn open_with_welcome(
    raw: &RawClient,
) -> Result<(Session, Welcome), Box<dyn std::error::Error>> {
    let mut session = raw.session();
    session.send(hello()).await?;
    let answered = next_frame(&mut session).await?;
    let session_server_frame::Frame::Welcome(welcome) = answered else {
        return Err(format!("the session was answered {answered:?}, not welcomed").into());
    };
    Ok((session, welcome))
}

/// Opens a Session whose `Hello` lists exactly `capabilities`, and answers the Welcome.
pub(crate) async fn open_listing(
    raw: &RawClient,
    capabilities: &[&str],
) -> Result<(Session, Welcome), Box<dyn std::error::Error>> {
    let mut session = raw.session();
    session.send(hello_listing(capabilities)).await?;
    let answered = next_frame(&mut session).await?;
    let session_server_frame::Frame::Welcome(welcome) = answered else {
        return Err(format!("the session was answered {answered:?}, not welcomed").into());
    };
    Ok((session, welcome))
}

/// Opens a Session that asks to resume `registrations` of the Session `previous_session_id`, and answers the
/// Welcome. The answers to the registrations follow it.
pub(crate) async fn open_resuming(
    raw: &RawClient,
    previous_session_id: &str,
    registrations: Vec<Register>,
) -> Result<(Session, Welcome), Box<dyn std::error::Error>> {
    open_resuming_attempts(raw, previous_session_id, registrations, Vec::new()).await
}

/// Like [`open_resuming`], reporting `in_flight` attempts as still running on the new Session.
pub(crate) async fn open_resuming_attempts(
    raw: &RawClient,
    previous_session_id: &str,
    registrations: Vec<Register>,
    in_flight: Vec<AttemptRef>,
) -> Result<(Session, Welcome), Box<dyn std::error::Error>> {
    let mut session = raw.session();
    let mut opening = hello();
    if let Some(session_client_frame::Frame::Hello(hello)) = &mut opening.frame {
        hello.resume = Some(Resume {
            previous_session_id: previous_session_id.to_owned(),
            registrations,
            in_flight,
        });
    }
    session.send(opening).await?;
    let answered = next_frame(&mut session).await?;
    let session_server_frame::Frame::Welcome(welcome) = answered else {
        return Err(format!("the session was answered {answered:?}, not welcomed").into());
    };
    Ok((session, welcome))
}

/// Sends a heartbeat that reports no attempt and answers the frames the node wrote before it acknowledged it:
/// the node serves one Session's frames in order, so everything the frames before the heartbeat made it write
/// is among them.
pub(crate) async fn heartbeat_acked(
    session: &mut Session,
) -> Result<Vec<session_server_frame::Frame>, Box<dyn std::error::Error>> {
    session
        .send(frame(session_client_frame::Frame::Heartbeat(
            Heartbeat::default(),
        )))
        .await?;
    let mut before = Vec::new();
    loop {
        match session.next(GRACE).await?.and_then(|frame| frame.frame) {
            Some(session_server_frame::Frame::HeartbeatAck(_)) => return Ok(before),
            Some(other) => before.push(other),
            None => return Err("the session ended".into()),
        }
    }
}

/// Sends a heartbeat reporting `attempts` as running, and answers what the node said of each.
pub(crate) async fn heartbeat_reporting(
    session: &mut Session,
    attempts: &[AttemptRef],
) -> Result<Vec<(AttemptRef, attempt_state::State)>, Box<dyn std::error::Error>> {
    heartbeat_carrying(session, attempts, None).await
}

/// Sends a heartbeat in which the handler of `attempt` reports `percent` done, and answers what the node said
/// of the attempt.
pub(crate) async fn heartbeat_reporting_progress(
    session: &mut Session,
    attempt: &AttemptRef,
    percent: u32,
) -> Result<Vec<(AttemptRef, attempt_state::State)>, Box<dyn std::error::Error>> {
    let report = Progress {
        percent: Some(percent),
        message: format!("{percent}% done"),
        at: None,
    };
    heartbeat_carrying(session, std::slice::from_ref(attempt), Some(report)).await
}

async fn heartbeat_carrying(
    session: &mut Session,
    attempts: &[AttemptRef],
    progress: Option<Progress>,
) -> Result<Vec<(AttemptRef, attempt_state::State)>, Box<dyn std::error::Error>> {
    session
        .send(frame(session_client_frame::Frame::Heartbeat(Heartbeat {
            in_flight: attempts
                .iter()
                .map(|attempt| AttemptHeartbeat {
                    r#ref: Some(attempt.clone()),
                    progress: progress.clone(),
                })
                .collect(),
        })))
        .await?;
    loop {
        match session.next(GRACE).await?.and_then(|frame| frame.frame) {
            Some(session_server_frame::Frame::HeartbeatAck(ack)) => {
                return ack
                    .attempts
                    .into_iter()
                    .map(|state| {
                        let attempt = state
                            .r#ref
                            .clone()
                            .ok_or("an attempt state without a reference")?;
                        Ok((attempt, state.state()))
                    })
                    .collect();
            }
            Some(_) => {}
            None => return Err("the session ended".into()),
        }
    }
}

pub(crate) async fn grant_credits(
    session: &mut Session,
    reg_id: &str,
    n: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    session
        .send(frame(session_client_frame::Frame::Grant(
            GrantInvocations {
                reg_id: reg_id.to_owned(),
                n,
            },
        )))
        .await?;
    Ok(())
}

pub(crate) fn billing_registration(reg_ref: &str, group: &str) -> Register {
    Register {
        reg_ref: reg_ref.to_owned(),
        group: group.to_owned(),
        ops: vec![Invoices::ISSUE.to_owned()],
        capacity: 1,
        descriptor_set: billing_contract::DESCRIPTOR_SET.to_vec(),
        descriptor_hash: billing_contract::CONTENT_HASH.to_owned(),
        ..Register::default()
    }
}

pub(crate) fn orders_registration(reg_ref: &str, group: &str) -> Register {
    Register {
        reg_ref: reg_ref.to_owned(),
        group: group.to_owned(),
        ops: vec![Orders::CREATE.to_owned()],
        capacity: 1,
        descriptor_set: example_contract::DESCRIPTOR_SET.to_vec(),
        descriptor_hash: example_contract::CONTENT_HASH.to_owned(),
        ..Register::default()
    }
}

pub(crate) enum Answer {
    Registered(Registered),
    Refused(RegisterFailed),
}

pub(crate) async fn register(
    session: &mut Session,
    registration: Register,
) -> Result<Answer, Box<dyn std::error::Error>> {
    session
        .send(frame(session_client_frame::Frame::Register(registration)))
        .await?;
    let answered = next_frame(session).await?;
    if let session_server_frame::Frame::Registered(registered) = answered {
        Ok(Answer::Registered(registered))
    } else if let session_server_frame::Frame::RegisterFailed(refused) = answered {
        Ok(Answer::Refused(refused))
    } else {
        Err(format!("a registration was answered {answered:?}").into())
    }
}

pub(crate) fn refusal(
    answer: Answer,
) -> Result<(String, WireReason, Vec<String>), Box<dyn std::error::Error>> {
    match answer {
        Answer::Refused(refused) => Ok((
            refused.reg_ref.clone(),
            refused.reason(),
            refused.violations,
        )),
        Answer::Registered(registered) => Err(format!(
            "a registration that had to be refused was accepted: {registered:?}"
        )
        .into()),
    }
}

pub(crate) fn result_frame(attempt: &AttemptRef, number: &str) -> SessionClientFrame {
    frame(session_client_frame::Frame::Result(WireResult {
        r#ref: Some(attempt.clone()),
        result: Some(wire_result::Result::Payload(
            billing::Invoice {
                number: number.to_owned(),
            }
            .encode_to_vec(),
        )),
    }))
}

pub(crate) fn order_result_frame(attempt: &AttemptRef, order_id: &str) -> SessionClientFrame {
    frame(session_client_frame::Frame::Result(WireResult {
        r#ref: Some(attempt.clone()),
        result: Some(wire_result::Result::Payload(
            example_contract::pb::CreateOrderResponse {
                order_id: order_id.to_owned(),
            }
            .encode_to_vec(),
        )),
    }))
}

pub(crate) async fn claimed_by_raw_responder(
    cluster: &Cluster,
    caller: &Client,
    order: &str,
) -> Result<(Session, CallHandle, AttemptRef), Box<dyn std::error::Error>> {
    let mut session = open(&cluster.raw_client(1).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, billing_registration("raw", "raw")).await?
    else {
        return Err("the registration was refused".into());
    };
    session
        .send(frame(session_client_frame::Frame::Grant(
            GrantInvocations {
                reg_id: registered.reg_id,
                n: 1,
            },
        )))
        .await?;
    let handle = accepted(caller, issue_call(order, LONG_CALL)?).await?;
    let session_server_frame::Frame::Invocation(invocation) = next_frame(&mut session).await?
    else {
        return Err("the session was given no invocation".into());
    };
    let attempt = invocation
        .r#ref
        .ok_or("the invocation has no attempt reference")?;
    Ok((session, handle, attempt))
}
