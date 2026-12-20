//! A call admitted while the only Responder of its group has no Session: the Session ended and the Responder has
//! not opened another yet. Its registrations are still leased, so the node counts the group's registrations and
//! the credits they last advertised, and queues the call.
//!
//! The cluster runs on the manual clock with a claim grace of five minutes and registrations leased for fifteen,
//! so the real time that passes never reaches either, and the Responder's absence lasts exactly as long as the
//! scenario holds the Session unopened.

use std::error::Error;

use ostrel_backend::types::ExpiryKind;
use ostrel_e2e::session_fence::has_ended;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, OutcomeCode as WireCode, session_server_frame,
};

use crate::capacity::{
    PAST_THE_GRACE, UNDER_THE_GRACE, UNDER_THE_WAIT, call_of, capacity, cluster_of, invocation,
    registered_without_credit, waiting_for_a_credit,
};
use crate::session::{
    billing_registration, grant_credits, heartbeat_acked, next_frame, open_resuming, result_frame,
};
use crate::support::{Test, invoice_of, outcome_of, recorded, triple};
use ostrel_e2e::cluster::Cluster;

/// A Responder that registered with a credit its last heartbeat advertised and then lost its Session: what the
/// node knows of it once it has ended the Session. The id of the registration and of the ended Session.
async fn away_after_advertising_a_credit(
    cluster: &Cluster,
) -> Result<(String, String), Box<dyn Error>> {
    let (mut session, reg_id, welcome) = registered_without_credit(cluster, "raw", 1).await?;
    grant_credits(&mut session, &reg_id, 1).await?;
    heartbeat_acked(&mut session).await?;
    drop(session);
    until("the node ending the Responder's Session", GRACE, || async {
        has_ended(&cluster.node(0).logs.lines(), &welcome.session_id).then_some(())
    })
    .await?;
    Ok((reg_id, welcome.session_id))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_waits_for_no_responder_ends_overloaded_not_executed_at_the_claim_grace_when_its_responder_never_comes_back()
-> Test {
    let cluster = cluster_of(capacity(None)?).await?;
    let (_reg_id, _session_id) = away_after_advertising_a_credit(&cluster).await?;
    let caller = cluster.client(0).await?;
    let (_handle, call_id) = call_of(&cluster, &caller, "responder-away").await?;

    cluster.advance_clock(UNDER_THE_GRACE).await?;
    cluster.until_reapers_passed(ExpiryKind::Queue).await?;
    let before = recorded(&cluster, 0, call_id).await?;
    cluster.advance_clock(PAST_THE_GRACE).await?;
    crate::waiting::until_in(&cluster, 0, call_id, WireState::Completed).await?;
    let ended = recorded(&cluster, 0, call_id).await?;

    assert_eq!(
        (before.state(), before.outcome),
        (WireState::Queued, None),
        "the call waits for the Responder until the claim grace is over"
    );
    let outcome = outcome_of(&ended)?;
    assert_eq!(
        triple(outcome),
        (WireCode::Overloaded, WireExecuted::No, ""),
        "the group still has registrations and none claimed the call"
    );
    assert_eq!(outcome.attempts, 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_declares_a_wait_for_a_responder_is_delivered_once_the_responder_has_a_session_again_within_the_wait()
-> Test {
    let cluster = cluster_of(waiting_for_a_credit()?).await?;
    let (reg_id, session_id) = away_after_advertising_a_credit(&cluster).await?;
    let caller = cluster.client(0).await?;
    let (handle, call_id) = call_of(&cluster, &caller, "responder-returns").await?;
    cluster.advance_clock(UNDER_THE_WAIT).await?;
    cluster.until_reapers_passed(ExpiryKind::Queue).await?;
    let before = recorded(&cluster, 0, call_id).await?;

    let mut registration = billing_registration("raw", "raw");
    registration.reg_id.clone_from(&reg_id);
    let (mut session, _welcome) = open_resuming(
        &cluster.raw_client(0).await?,
        &session_id,
        vec![registration],
    )
    .await?;
    let answered = next_frame(&mut session).await?;
    let session_server_frame::Frame::Registered(_) = answered else {
        return Err(format!("the resumed registration was answered {answered:?}").into());
    };
    grant_credits(&mut session, &reg_id, 1).await?;
    let attempt = invocation(&mut session).await?;
    session
        .send(result_frame(&attempt, "INV-responder-returns"))
        .await?;

    assert_eq!(
        (before.state(), before.outcome),
        (WireState::Queued, None),
        "the claim grace is over, and the call still waits for the Responder it declared a wait for"
    );
    assert_eq!(
        invoice_of(bounded("the result", GRACE, handle.result()).await?)?,
        "INV-responder-returns"
    );
    let ended = recorded(&cluster, 0, call_id).await?;
    let outcome = outcome_of(&ended)?;
    assert_eq!(triple(outcome), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(outcome.attempts, 1);
    Ok(())
}
