//! The parties waiting on a running call, the caller that made it and a duplicate attached through its
//! idempotency key, are answered by a notification of the call and by their poll, and each mechanism alone is
//! enough: the cancel of the call answers both before any move of the clock where the poll is out of reach, and
//! answers both by the poll alone where the notification of the call is dropped.

use std::time::Duration;

use ostrel_core::armed_waits::ATTACHMENT_POLL_LABEL;
use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::interference::Interventions;
use ostrel_e2e::node_config::Timing;
use ostrel_e2e::wait::{GRACE, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::ostrel::gateway::v1::{
    CancelRequest, Executed as WireExecuted, OutcomeCode as WireCode, cancel_request,
};

use crate::support::{
    Test, accepted_frame, cluster_with, create_header_frame, final_of, on_a_manual_clock, triple,
    with_tokens_out_of_reach_of_the_clock,
};

const NODES: usize = 2;
const REASON: &str = "done with it";
/// A poll no move of the clock of a scenario reaches.
const POLL_OUT_OF_REACH: Duration = Duration::from_hours(6);
const PARTY_NODE: usize = 0;
const RESPONDER_NODE: usize = 1;

/// The cancel of the call `call_id` through the node of the responder, not the node of the parties, which then
/// learn that the call ended only by a notification or by their poll.
async fn cancelled_through_the_responders_node(
    cluster: &ostrel_e2e::cluster::Cluster,
    call_id: &str,
) -> Test {
    cluster
        .raw_client(RESPONDER_NODE)
        .await?
        .cancel(CancelRequest {
            selector: Some(cancel_request::Selector::CallId(call_id.to_owned())),
            reason: REASON.to_owned(),
            on_behalf_of: String::new(),
        })
        .await?;
    Ok(())
}

/// Waits until the node of the parties is subscribed to the channel of the call in Redis. A party opens its watch
/// within a bound of real time and polls instead where the Backend does not answer in it, so a cancel made before
/// the subscription would reach no party by notification, and a scenario about the notification would wait for
/// what no longer comes.
async fn until_the_call_is_watched(cluster: &ostrel_e2e::cluster::Cluster, call_id: &str) -> Test {
    until(
        "the channel of the call having a subscriber",
        GRACE,
        || async {
            let channels = cluster
                .redis
                .subscribed_channels(&format!("*{call_id}*"))
                .await
                .ok()?;
            (!channels.is_empty()).then_some(())
        },
    )
    .await?;
    Ok(())
}

fn options(poll_interval: Duration) -> ClusterOptions {
    let mut manual = on_a_manual_clock(NODES);
    manual.extra.interference = true;
    manual.timing = Timing {
        poll_interval,
        ..manual.timing
    };
    with_tokens_out_of_reach_of_the_clock(manual)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_answers_the_caller_and_an_attached_duplicate_by_its_notification_with_the_poll_out_of_reach()
-> Test {
    let cluster = cluster_with(options(POLL_OUT_OF_REACH)).await?;
    let mut responder = cluster.responder(RESPONDER_NODE, "warehouse", 2)?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::AfterCancelled("held".to_owned()).order_id("notified");
    let raw = cluster.raw_client(PARTY_NODE).await?;
    let mut caller = raw.invoke();
    caller.send(create_header_frame(&order)).await?;
    let first = accepted_frame(&mut caller).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let mut duplicate = raw.invoke();
    duplicate.send(create_header_frame(&order)).await?;
    let joined = accepted_frame(&mut duplicate).await?;
    until_the_call_is_watched(&cluster, &first.call_id).await?;

    cancelled_through_the_responders_node(&cluster, &first.call_id).await?;
    let caller_final = final_of(&mut caller).await?;
    let duplicate_final = final_of(&mut duplicate).await?;

    assert!(!first.attached);
    assert!(joined.attached);
    assert_eq!(joined.call_id, first.call_id);
    for done in [&caller_final, &duplicate_final] {
        assert_eq!(
            triple(
                done.outcome
                    .as_ref()
                    .ok_or("the final frame has no outcome")?
            ),
            (WireCode::Cancelled, WireExecuted::Unknown, "")
        );
    }
    responder.release("held").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_answers_the_caller_and_an_attached_duplicate_by_their_poll_when_the_notification_of_the_call_is_dropped()
-> Test {
    let cluster = cluster_with(options(Timing::default().poll_interval)).await?;
    let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
    let mut responder = cluster.responder(RESPONDER_NODE, "warehouse", 2)?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::AfterCancelled("held".to_owned()).order_id("polled");
    let raw = cluster.raw_client(PARTY_NODE).await?;
    let mut caller = raw.invoke();
    caller.send(create_header_frame(&order)).await?;
    let first = accepted_frame(&mut caller).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let mut duplicate = raw.invoke();
    duplicate.send(create_header_frame(&order)).await?;
    let joined = accepted_frame(&mut duplicate).await?;
    until_the_call_is_watched(&cluster, &first.call_id).await?;
    let launch = cluster
        .nodes
        .get(PARTY_NODE)
        .ok_or("the party node is no node")?
        .launch_token()
        .to_owned();
    interventions.drop_notifications(&launch, "CallChanged")?;
    cluster
        .until_every_instance_asleep(PARTY_NODE, ATTACHMENT_POLL_LABEL)
        .await?;

    cancelled_through_the_responders_node(&cluster, &first.call_id).await?;
    interventions
        .until_acknowledged(&launch, "dropped CallChanged")
        .await?;
    cluster.advance_clock(cluster.poll_interval()).await?;
    let caller_final = final_of(&mut caller).await?;
    let duplicate_final = final_of(&mut duplicate).await?;

    assert!(!first.attached);
    assert!(joined.attached);
    for done in [&caller_final, &duplicate_final] {
        assert_eq!(
            triple(
                done.outcome
                    .as_ref()
                    .ok_or("the final frame has no outcome")?
            ),
            (WireCode::Cancelled, WireExecuted::Unknown, "")
        );
    }
    responder.release("held").await?;
    Ok(())
}
