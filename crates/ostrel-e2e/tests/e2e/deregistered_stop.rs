//! A stop of an attempt whose registration its responder deregistered still reaches that responder's Session
//! at once, as a `CancelInvocation`, and the attempt's result is still accepted.
//!
//! The SDK deregisters only when it ends its Session, so the responder is a Session written by hand. It sends
//! no heartbeat that lists the attempt, which is the only other way the node learns the Session still runs it.

use std::error::Error;

use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttemptRef, Deregister, session_client_frame, session_server_frame,
};
use ostrel_sdk::{CallHandle, CancelReason, Completion, OutcomeCode};

use crate::session::{
    Answer, Session, billing_registration, frame, grant_credits, heartbeat_acked,
    open_with_welcome, register, result_frame,
};
use crate::support::{LONGEST_CALL, Test, accepted, cluster_serving_contracts, issue_call};

const REASON: &str = "no longer wanted";

async fn deregistered_while_running(
    invoice: &str,
) -> Result<
    (
        ostrel_e2e::cluster::Cluster,
        Session,
        AttemptRef,
        CallHandle,
        String,
    ),
    Box<dyn Error>,
> {
    let cluster = cluster_serving_contracts(1).await?;
    let (mut session, _welcome) = open_with_welcome(&cluster.raw_client(0).await?).await?;
    let Answer::Registered(registered) =
        register(&mut session, billing_registration("raw", "raw")).await?
    else {
        return Err("the registration was refused".into());
    };
    grant_credits(&mut session, &registered.reg_id, 1).await?;
    let caller = cluster.client(0).await?;
    let handle = accepted(&caller, issue_call(invoice, LONGEST_CALL)?).await?;
    let session_server_frame::Frame::Invocation(invocation) =
        crate::session::next_frame(&mut session).await?
    else {
        return Err("the session was given no invocation".into());
    };
    let attempt = invocation
        .r#ref
        .ok_or("the invocation has no attempt reference")?;
    Ok((cluster, session, attempt, handle, registered.reg_id))
}

async fn deregister(session: &mut Session, reg_id: String) -> Result<(), Box<dyn Error>> {
    session
        .send(frame(session_client_frame::Frame::Deregister(Deregister {
            reg_id,
        })))
        .await?;
    let before = heartbeat_acked(session).await?;
    assert_eq!(
        before,
        Vec::new(),
        "the node wrote nothing for the deregistration"
    );
    Ok(())
}

fn cancel_of(
    frame: session_server_frame::Frame,
) -> Result<ostrel_gateway_proto::ostrel::gateway::v1::CancelInvocation, Box<dyn Error>> {
    match frame {
        session_server_frame::Frame::Cancel(cancel) => Ok(cancel),
        other @ (session_server_frame::Frame::Welcome(_)
        | session_server_frame::Frame::Registered(_)
        | session_server_frame::Frame::RegisterFailed(_)
        | session_server_frame::Frame::Invocation(_)
        | session_server_frame::Frame::HeartbeatAck(_)
        | session_server_frame::Frame::ResultAck(_)
        | session_server_frame::Frame::Item(_)
        | session_server_frame::Frame::StreamCredits(_)
        | session_server_frame::Frame::HalfClose(_)
        | session_server_frame::Frame::StreamEnd(_)
        | session_server_frame::Frame::ReauthOk(_)
        | session_server_frame::Frame::GoAway(_)
        | session_server_frame::Frame::Drained(_)) => {
            Err(format!("a CancelInvocation was expected, not {other:?}").into())
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_after_the_registration_was_deregistered_reaches_the_responder_at_once() -> Test {
    let (_cluster, mut session, attempt, handle, reg_id) =
        deregistered_while_running("INV-deregistered").await?;
    deregister(&mut session, reg_id).await?;

    handle
        .cancel(CancelReason::try_from(REASON.to_owned())?)
        .await?;
    let told = cancel_of(crate::session::next_frame(&mut session).await?)?;

    assert_eq!(told.r#ref, Some(attempt.clone()));
    assert_eq!(told.reason, REASON);
    session
        .send(result_frame(&attempt, "INV-deregistered"))
        .await?;
    let session_server_frame::Frame::ResultAck(ack) =
        crate::session::next_frame(&mut session).await?
    else {
        return Err("the result was not acknowledged".into());
    };
    assert_eq!((ack.accepted, ack.retry), (true, false));
    let completion = bounded("the call ending", GRACE, handle.result()).await?;
    let Completion::Failed(cancelled) = completion else {
        return Err(format!("the call ended {completion:?}, not cancelled").into());
    };
    assert_eq!(cancelled.code(), OutcomeCode::Cancelled);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deregistration_after_the_stop_was_told_sends_no_second_cancel() -> Test {
    let (_cluster, mut session, attempt, handle, reg_id) =
        deregistered_while_running("INV-stop-first").await?;
    handle
        .cancel(CancelReason::try_from(REASON.to_owned())?)
        .await?;
    let told = cancel_of(crate::session::next_frame(&mut session).await?)?;
    assert_eq!(told.r#ref, Some(attempt));

    session
        .send(frame(session_client_frame::Frame::Deregister(Deregister {
            reg_id,
        })))
        .await?;
    let after = heartbeat_acked(&mut session).await?;

    assert_eq!(
        after,
        Vec::new(),
        "nothing followed the first CancelInvocation"
    );
    Ok(())
}
