//! What a node answers to frames and bytes no well-formed client writes, and that it serves on.

use ostrel_contract_fixtures::billing_contract::Invoices;
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::raw_client::{RawError, RawStream, hello};
use ostrel_e2e::wait::{GRACE, read_within};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallHeader, CancelCall, Executed as WireExecuted, Final, InvokeClientFrame,
    OutcomeCode as WireCode, Register, RejectReason as WireReason, SessionClientFrame,
    SessionServerFrame, invoke_client_frame, session_client_frame,
};
use ostrel_sdk::{Executed, OutcomeCode};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tonic::Code;

use crate::session::{frame, open};
use crate::support::{
    Test, accepted_call_id, cluster_serving_contracts, failed, final_of, invoice_of, issue_call,
    issue_header_frame,
};

/// A status code and message, or what else the stream did.
pub(crate) async fn status_of<Out, In: std::fmt::Debug>(
    stream: &mut RawStream<Out, In>,
) -> Result<(Code, String), Box<dyn std::error::Error>> {
    read_within::<_, Box<dyn std::error::Error>>("the status of a stream", GRACE, async {
        loop {
            match stream.next(GRACE).await {
                Err(RawError::Status(status)) => {
                    return Ok((status.code(), status.message().to_owned()));
                }
                Ok(Some(_frame)) => {}
                Ok(None) => return Ok((Code::Ok, "the stream ended without a status".to_owned())),
                Err(other) => return Err(other.into()),
            }
        }
    })
    .await
}

fn header(frame_of: invoke_client_frame::Frame) -> InvokeClientFrame {
    InvokeClientFrame {
        frame: Some(frame_of),
    }
}

fn header_of(op: &str, payload: Vec<u8>) -> InvokeClientFrame {
    header(invoke_client_frame::Frame::Header(CallHeader {
        op: op.to_owned(),
        payload: Some(payload),
        ..CallHeader::default()
    }))
}

/// That the node answers a call of a well-formed client as it always does, and is ready.
async fn serves_on(cluster: &Cluster) -> Result<(), Box<dyn std::error::Error>> {
    let after = cluster
        .client(0)
        .await?
        .call(issue_call(
            "after-the-abuse",
            ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES,
        )?)
        .await;
    let after = failed(after)?;
    assert_eq!(
        (after.code(), after.executed()),
        (OutcomeCode::NoResponders, Executed::No)
    );
    assert_eq!(cluster.node(0).ready_status().await, Ok(Some(200)));
    Ok(())
}

fn refusal_of(
    done: Final,
) -> Result<(WireCode, WireExecuted, WireReason, String), Box<dyn std::error::Error>> {
    let outcome = done.outcome.ok_or("the refusal has no outcome")?;
    Ok((
        outcome.code(),
        outcome.executed(),
        outcome.reject_reason(),
        outcome.detail,
    ))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_stream_that_breaks_the_protocol_ends_with_the_status_it_names_and_the_stream_open_beside_it_ends_with_its_outcome()
-> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let mut responder = cluster.responder(0, "warehouse", 4)?;
    responder.until_ready(GRACE).await?;
    let raw = cluster.raw_client(0).await?;
    let held = |name: &str| Behaviour::Gate("open".to_owned()).order_id(name);
    let mut bystander = raw.invoke();
    bystander
        .send(issue_header_frame(&held("bystander")))
        .await?;
    accepted_call_id(&mut bystander).await?;

    let mut second_header = raw.invoke();
    second_header.send(issue_header_frame(&held("one"))).await?;
    accepted_call_id(&mut second_header).await?;
    second_header.send(issue_header_frame("two")).await?;
    let second_header = status_of(&mut second_header).await?;
    let mut cancel_first = raw.invoke();
    cancel_first
        .send(header(invoke_client_frame::Frame::Cancel(
            CancelCall::default(),
        )))
        .await?;
    let cancel_first = status_of(&mut cancel_first).await?;
    let mut no_header = raw.invoke();
    no_header.close();
    let no_header = status_of(&mut no_header).await?;
    let mut unknown_op = raw.invoke();
    unknown_op
        .send(header_of("acme.billing.v1.Invoices/Nope", Vec::new()))
        .await?;
    let unknown_op = refusal_of(final_of(&mut unknown_op).await?)?;
    let mut not_an_op = raw.invoke();
    not_an_op.send(header_of("not an op", Vec::new())).await?;
    let not_an_op = refusal_of(final_of(&mut not_an_op).await?)?;

    assert_eq!(
        second_header,
        (
            Code::InvalidArgument,
            "an accepted request-response call takes only a cancel or a detach frame".to_owned()
        )
    );
    assert_eq!(
        cancel_first,
        (
            Code::InvalidArgument,
            "the first frame of a call stream must be its header".to_owned()
        )
    );
    assert_eq!(
        no_header,
        (
            Code::InvalidArgument,
            "the call stream ended before its header frame".to_owned()
        )
    );
    let unknown = (
        WireCode::Rejected,
        WireExecuted::No,
        WireReason::NotFound,
        "unknown op".to_owned(),
    );
    assert_eq!(unknown_op, unknown);
    assert_eq!(not_an_op, unknown);
    responder.release("open").await?;
    let finished = final_of(&mut bystander).await?;
    assert!(
        finished.outcome.is_some(),
        "the stream that was open all along ends with its outcome"
    );
    let after = cluster
        .client(0)
        .await?
        .call(issue_call(
            "after-the-abuse",
            ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES,
        )?)
        .await;
    assert_eq!(invoice_of(after)?, invoice_number("after-the-abuse"));
    assert_eq!(cluster.node(0).ready_status().await, Ok(Some(200)));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_breaks_the_protocol_ends_with_the_status_it_names() -> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let raw = cluster.raw_client(0).await?;

    let mut register_first: RawStream<SessionClientFrame, SessionServerFrame> = raw.session();
    register_first
        .send(frame(session_client_frame::Frame::Register(
            Register::default(),
        )))
        .await?;
    let register_first = status_of(&mut register_first).await?;
    let mut hello_twice = open(&raw).await?;
    hello_twice.send(hello()).await?;
    let hello_twice = status_of(&mut hello_twice).await?;

    assert_eq!(
        register_first,
        (
            Code::InvalidArgument,
            "the first frame of a session must be its hello".to_owned()
        )
    );
    assert_eq!(
        hello_twice,
        (
            Code::InvalidArgument,
            "a session is opened by one hello".to_owned()
        )
    );
    serves_on(&cluster).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_frame_past_the_message_limit_is_refused_and_a_connection_of_garbage_is_closed() -> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let raw = cluster.raw_client(0).await?;
    let mut oversized = raw.invoke();
    oversized
        .send(header_of(Invoices::ISSUE, vec![0_u8; 33 * 1024 * 1024]))
        .await?;
    let oversized = status_of(&mut oversized).await?;
    let mut connection = TcpStream::connect(cluster.data_address(0)).await?;
    connection
        .write_all(
            b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\xff\xff\xff\xff garbage after a valid preface",
        )
        .await?;
    let mut answered = Vec::new();
    let closed = tokio::time::timeout(GRACE, connection.read_to_end(&mut answered)).await;

    assert_eq!(
        oversized,
        (
            Code::OutOfRange,
            "Error, decoded message length too large: found 34603050 bytes, the limit is: 33554432 bytes"
                .to_owned()
        )
    );
    assert!(
        closed.is_ok(),
        "the node closes a connection that sent garbage"
    );
    serves_on(&cluster).await
}
