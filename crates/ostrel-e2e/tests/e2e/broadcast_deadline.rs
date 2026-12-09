//! A Broadcast that waits for a group ends `INCOMPLETE` with no branch at its deadline when the deadline comes
//! before the end of its wait, never with a bare `DEADLINE_EXCEEDED`, on the manual clock of the cluster.

use std::error::Error;
use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::raw_client::RawStream;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{
    BranchResult, CallState as WireState, Executed as WireExecuted, InvokeClientFrame,
    InvokeServerFrame, OutcomeCode as WireCode,
};
use ostrel_testkit::broadcast_contract::Notices;

use crate::broadcast::notice_header;
use crate::support::{
    LONGEST_CALL, Test, accepted_frame, broadcast_final_of, cluster_serving_broadcast_with,
    options, recorded, triple,
};
use crate::waiting::until_in;

const WAIT: Duration = Duration::from_mins(10);
const DEADLINE: Duration = Duration::from_mins(5);
const PAST_THE_DEADLINE: Duration = Duration::from_mins(6);

fn waiting_for_a_group() -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                op_timeout: Some(LONGEST_CALL),
                wait_for_responder: Some(WAIT),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        timing: Timing {
            lease_ttl: Duration::from_hours(3),
            ..Timing::default()
        },
        ..options(1)
    }
}

async fn waiting_broadcast(
    cluster: &Cluster,
    notice_id: &str,
) -> Result<
    (
        ostrel_e2e::raw_client::RawClient,
        RawStream<InvokeClientFrame, InvokeServerFrame>,
        CallId,
    ),
    Box<dyn Error>,
> {
    let client = cluster.raw_client(0).await?;
    let mut stream = client.invoke();
    stream
        .send(notice_header(Notices::ANNOUNCE, notice_id, DEADLINE)?)
        .await?;
    let call_id = accepted_frame(&mut stream).await?.call_id.parse()?;
    until_in(cluster, 0, call_id, WireState::Waiting).await?;
    Ok((client, stream, call_id))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broadcast_that_waits_for_a_group_ends_incomplete_at_its_deadline_and_not_at_the_end_of_its_wait()
-> Test {
    let cluster = cluster_serving_broadcast_with(waiting_for_a_group()).await?;
    let (_client, mut stream, call_id) = waiting_broadcast(&cluster, "deadline-wait").await?;

    cluster.advance_clock(PAST_THE_DEADLINE).await?;
    let done = bounded(
        "the Broadcast ending",
        GRACE,
        broadcast_final_of(&mut stream),
    )
    .await??;
    cluster.until_reapers_passed(ExpiryKind::Wait).await?;

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Incomplete, WireExecuted::No, ""),
        "{outcome:?}"
    );
    assert_eq!(outcome.attempts, 0, "the Broadcast was never dispatched");
    assert_eq!(done.branches, Vec::<BranchResult>::new());
    let kept = recorded(&cluster, 0, call_id).await?;
    assert_eq!(kept.state(), WireState::Completed);
    let kept = kept.outcome.as_ref().ok_or("no kept outcome")?;
    assert_eq!(triple(kept), (WireCode::Incomplete, WireExecuted::No, ""));
    Ok(())
}
