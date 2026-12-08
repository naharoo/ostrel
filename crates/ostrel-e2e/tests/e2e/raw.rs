//! The frames of the gateway protocol written by hand, which the SDK would never write or never write so.

use ostrel_e2e::raw_client::{RawStream, call_header, hello};
use ostrel_e2e::wait::GRACE;
use ostrel_proto::ostrel::gateway::v1::{
    CallHeader, GrantInvocations, InvokeClientFrame, InvokeServerFrame, OutcomeCode as WireCode,
    Register, Result as WireResult, SessionClientFrame, SessionServerFrame, invoke_client_frame,
    invoke_server_frame, result as wire_result, session_client_frame, session_server_frame,
};
use ostrel_testkit::billing_contract::{self, Invoices, pb as billing};
use prost::Message as _;

use crate::support::{Test, accepted, cluster_serving_contracts, invoice_of, issue_call};

fn header(header: CallHeader) -> InvokeClientFrame {
    InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(header)),
    }
}

fn is_final(frame: &InvokeServerFrame) -> bool {
    matches!(frame.frame, Some(invoke_server_frame::Frame::Final(_)))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_well_formed_raw_call_is_served_by_a_warehouse_responder_and_ends_ok_with_its_payload()
-> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let sdk = cluster.client(0).await?;
    cluster.until_serving(&sdk).await?;
    let raw = cluster.raw_client(0).await?;
    let mut call = raw.invoke();

    call.send(header(call_header(
        Invoices::ISSUE,
        billing::IssueRequest {
            order_id: "raw-1".to_owned(),
        }
        .encode_to_vec(),
    )))
    .await?;
    let frames: Vec<_> = call
        .collect_until(GRACE, is_final)
        .await?
        .into_iter()
        .filter_map(|frame| frame.frame)
        .filter(|frame| !matches!(frame, invoke_server_frame::Frame::Keepalive(_)))
        .collect();

    let [
        invoke_server_frame::Frame::Accepted(accepted),
        invoke_server_frame::Frame::Final(done),
    ] = frames.as_slice()
    else {
        return Err(format!("the call answered {frames:?}").into());
    };
    let outcome = done
        .outcome
        .clone()
        .ok_or("the final frame has no outcome")?;
    assert_ne!(accepted.call_id, "");
    assert!(!accepted.attached);
    assert_eq!(
        (outcome.code(), outcome.attempts, outcome.call_id.as_str()),
        (WireCode::Ok, 1, accepted.call_id.as_str())
    );
    assert_eq!(
        billing::Invoice::decode(done.payload.as_slice())?.number,
        ostrel_e2e::warehouse::invoice_number("raw-1")
    );
    assert_eq!(responder.count("started raw-1"), 1);
    Ok(())
}

async fn expect_session_frame(
    session: &mut RawStream<SessionClientFrame, SessionServerFrame>,
) -> Result<session_server_frame::Frame, Box<dyn std::error::Error>> {
    session
        .next(GRACE)
        .await?
        .and_then(|frame| frame.frame)
        .ok_or_else(|| "the session ended".into())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_raw_responder_session_serves_the_call_of_an_sdk_caller_and_is_acknowledged() -> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let caller = cluster.client(0).await?;
    let raw = cluster.raw_client(1).await?;
    let mut session = raw.session();
    session.send(hello()).await?;
    let session_frame = |frame| SessionClientFrame { frame: Some(frame) };
    assert!(matches!(
        expect_session_frame(&mut session).await?,
        session_server_frame::Frame::Welcome(_)
    ));
    session
        .send(session_frame(session_client_frame::Frame::Register(
            Register {
                reg_ref: "r-1".to_owned(),
                group: "raw".to_owned(),
                ops: vec![Invoices::ISSUE.to_owned()],
                capacity: 1,
                descriptor_set: billing_contract::DESCRIPTOR_SET.to_vec(),
                descriptor_hash: billing_contract::CONTENT_HASH.to_owned(),
                ..Register::default()
            },
        )))
        .await?;
    let session_frame_registered = expect_session_frame(&mut session).await?;
    let session_server_frame::Frame::Registered(registered) = session_frame_registered else {
        return Err(format!("the registration answered {session_frame_registered:?}").into());
    };
    assert_eq!(registered.reg_ref, "r-1");
    session
        .send(session_frame(session_client_frame::Frame::Grant(
            GrantInvocations {
                reg_id: registered.reg_id,
                n: 1,
            },
        )))
        .await?;
    let handle = accepted(
        &caller,
        issue_call("raw-2", ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES)?,
    )
    .await?;

    let session_frame_invocation = expect_session_frame(&mut session).await?;
    let session_server_frame::Frame::Invocation(invocation) = session_frame_invocation else {
        return Err(format!("the session was given {session_frame_invocation:?}").into());
    };
    session
        .send(session_frame(session_client_frame::Frame::Result(
            WireResult {
                r#ref: invocation.r#ref.clone(),
                result: Some(wire_result::Result::Payload(
                    billing::Invoice {
                        number: "INV-raw".to_owned(),
                    }
                    .encode_to_vec(),
                )),
            },
        )))
        .await?;

    let acknowledged = expect_session_frame(&mut session).await?;
    let session_server_frame::Frame::ResultAck(ack) = acknowledged else {
        return Err(format!("the result was answered {acknowledged:?}").into());
    };
    assert_eq!((ack.accepted, ack.retry), (true, false));
    assert_eq!(invoice_of(handle.result().await)?, "INV-raw");
    Ok(())
}
