//! What a result that arrives while an attempt is stopping does to its call, with and without the stop grace
//! having ended. The handler is a Session written by hand and the manual clock moves the cluster across the
//! grace.

use std::error::Error;
use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::wait::{GRACE, until};
use ostrel_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, OutcomeCode as WireCode, attempt_state,
    session_server_frame,
};
use ostrel_sdk::CancelReason;

use crate::progress::{holding_an_attempt, state_of};
use crate::session::{next_frame, result_frame};
use crate::support::{
    LEASE_TTL, LONGEST_CALL, Test, cluster_with, options, outcome_of, recorded, triple,
    watching_reapers,
};

const STOP_GRACE: Duration = Duration::from_mins(5);
const UNDER_THE_GRACE: Duration = Duration::from_mins(4);
const PAST_THE_GRACE: Duration = Duration::from_mins(6);

fn with_a_stop_grace() -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                op_timeout: Some(LONGEST_CALL),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        timing: Timing {
            lease_ttl: LEASE_TTL,
            stop_grace: Some(STOP_GRACE),
            ..Timing::default()
        },
        ..options(1)
    }
}

async fn cancelled_attempt(
    invoice: &str,
) -> Result<
    (
        ostrel_e2e::cluster::Cluster,
        crate::session::Session,
        ostrel_proto::ostrel::gateway::v1::AttemptRef,
        ostrel_sdk::CallHandle,
        ostrel_proto::identifiers::CallId,
    ),
    Box<dyn Error>,
> {
    let cluster = cluster_with(watching_reapers(with_a_stop_grace())).await?;
    let (mut session, attempt, handle, call_id) = holding_an_attempt(&cluster, invoice).await?;
    handle
        .cancel(CancelReason::try_from("no longer wanted".to_owned())?)
        .await?;
    assert_eq!(
        state_of(&mut session, &attempt).await?,
        attempt_state::State::CancelRequested
    );
    Ok((cluster, session, attempt, handle, call_id))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_that_arrives_before_the_stop_grace_ends_is_accepted_and_is_the_outcome_of_the_call()
-> Test {
    let (cluster, mut session, attempt, _handle, call_id) =
        cancelled_attempt("INV-in-grace").await?;
    cluster.advance_clock(UNDER_THE_GRACE).await?;
    cluster.until_reapers_passed(ExpiryKind::StopGrace).await?;
    let waiting = recorded(&cluster, 0, call_id).await?;

    session.send(result_frame(&attempt, "INV-in-grace")).await?;
    let session_server_frame::Frame::ResultAck(ack) = next_frame(&mut session).await? else {
        return Err("the result was not acknowledged".into());
    };
    let status = until("the call ending", GRACE, || async {
        let status = recorded(&cluster, 0, call_id).await.ok()?;
        (status.state() == WireState::Completed).then_some(status)
    })
    .await?;

    assert_eq!(waiting.state(), WireState::Running);
    assert_eq!((ack.accepted, ack.retry), (true, false));
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_that_arrives_after_the_stop_grace_ended_is_refused_and_changes_nothing() -> Test {
    let (cluster, mut session, attempt, _handle, call_id) =
        cancelled_attempt("INV-after-grace").await?;
    cluster.advance_clock(PAST_THE_GRACE).await?;
    cluster.until_reapers_passed(ExpiryKind::StopGrace).await?;
    let ended_by_the_grace = until("the call ending", GRACE, || async {
        let status = recorded(&cluster, 0, call_id).await.ok()?;
        (status.state() == WireState::Completed).then_some(status)
    })
    .await?;

    session
        .send(result_frame(&attempt, "INV-after-grace"))
        .await?;
    let session_server_frame::Frame::ResultAck(ack) = next_frame(&mut session).await? else {
        return Err("the result was not acknowledged".into());
    };
    let after = recorded(&cluster, 0, call_id).await?;

    assert_eq!((ack.accepted, ack.retry), (false, false));
    let outcome = outcome_of(&ended_by_the_grace)?;
    assert_eq!(
        triple(outcome),
        (WireCode::Cancelled, WireExecuted::Unknown, "")
    );
    assert_eq!(outcome_of(&after)?, outcome);
    assert_eq!(after.state(), WireState::Completed);
    Ok(())
}
