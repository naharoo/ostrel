//! The parties waiting on a running call, the caller that made it and a duplicate attached through its
//! idempotency key, are answered by a notification of the call and by their poll, and each mechanism alone is
//! enough: the cancel of the call answers both before any move of the clock where the poll is out of reach, and
//! answers both by the poll alone where the notification of the call is dropped. A responder of the party's own
//! node that records the result answers its caller by the node's own wake, with the poll out of reach, whether the
//! notification is dropped or has not yet reached the node.

use std::time::Duration;

use ostrel_core::armed_waits::{ATTACHMENT_POLL_LABEL, CALL_WATCH_LABEL, instance_label};
use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::interference::Interventions;
use ostrel_e2e::node_config::Timing;
use ostrel_e2e::raw_client::RawStream;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::GRACE;
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CancelRequest, Executed as WireExecuted, Final, InvokeClientFrame, InvokeServerFrame,
    OutcomeCode as WireCode, cancel_request,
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
/// The caller and the duplicate attached through its idempotency key.
const PARTIES: usize = 2;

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

/// Waits until the node of the parties holds the open watch of the call for both of its parties. A party is marked
/// exactly while its watch holds a live subscription. A party opens its watch within a bound of its node's
/// clock (`CallWatch::OPEN_BOUND`) and polls instead where the Backend does not subscribe it in that time, or refuses:
/// such a party is never marked, and the mark of one whose subscription ended is dropped, so the wait fails here
/// saying how many parties were marked, and the scenario never goes on to wait for a notification that no longer
/// comes. There is no retry: a party that did not get its subscription fails the scenario, truthfully.
async fn until_both_parties_watch(cluster: &ostrel_e2e::cluster::Cluster, call_id: &str) -> Test {
    cluster
        .until_exactly_instances_live(
            PARTY_NODE,
            &instance_label(CALL_WATCH_LABEL, &call_id),
            PARTIES,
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
    until_both_parties_watch(&cluster, &first.call_id).await?;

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
    until_both_parties_watch(&cluster, &first.call_id).await?;
    let launch = cluster
        .nodes
        .get(PARTY_NODE)
        .ok_or("the party node is no node")?
        .launch_token()
        .to_owned();
    interventions.drop_notifications(&launch, "CallChanged")?;
    cluster
        .until_exactly_instances_asleep(
            PARTY_NODE,
            &instance_label(ATTACHMENT_POLL_LABEL, &first.call_id),
            PARTIES,
        )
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

/// A call whose handler is held by a responder of the caller's own node, with its caller watching it and asleep
/// in its poll.
struct HeldOnTheCallersOwnNode {
    responder: ResponderProcess,
    caller: RawStream<InvokeClientFrame, InvokeServerFrame>,
    /// The launch of the node of the caller and the responder.
    launch: String,
}

async fn held_on_the_callers_own_node(
    cluster: &ostrel_e2e::cluster::Cluster,
    name: &str,
) -> Result<HeldOnTheCallersOwnNode, Box<dyn std::error::Error>> {
    let responder = cluster.responder(PARTY_NODE, "warehouse", 2)?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id(name);
    let mut caller = cluster.raw_client(PARTY_NODE).await?.invoke();
    caller.send(create_header_frame(&order)).await?;
    let accepted = accepted_frame(&mut caller).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    cluster
        .until_exactly_instances_live(
            PARTY_NODE,
            &instance_label(CALL_WATCH_LABEL, &accepted.call_id),
            1,
        )
        .await?;
    cluster
        .until_exactly_instances_asleep(
            PARTY_NODE,
            &instance_label(ATTACHMENT_POLL_LABEL, &accepted.call_id),
            1,
        )
        .await?;
    let launch = cluster
        .nodes
        .get(PARTY_NODE)
        .ok_or("the party node is no node")?
        .launch_token()
        .to_owned();
    Ok(HeldOnTheCallersOwnNode {
        responder,
        caller,
        launch,
    })
}

fn answered_ok(done: &Final) -> Test {
    assert_eq!(
        triple(
            done.outcome
                .as_ref()
                .ok_or("the final frame has no outcome")?
        )
        .0,
        WireCode::Ok
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_recorded_by_a_responder_of_the_callers_own_node_answers_the_caller_with_the_notification_dropped_and_the_poll_out_of_reach()
-> Test {
    let cluster = cluster_with(options(POLL_OUT_OF_REACH)).await?;
    let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
    let HeldOnTheCallersOwnNode {
        mut responder,
        mut caller,
        launch,
    } = held_on_the_callers_own_node(&cluster, "woken-locally").await?;
    interventions.drop_notifications(&launch, "CallChanged")?;

    responder.release("held").await?;
    // Not ordered on `dropped CallChanged`: the node's own wake may answer the caller and close its watch before
    // the notification reaches the node, which then has no watch to drop it from. The drop armed before the
    // result is recorded is what keeps the notification from the caller, in either order.
    let done = final_of(&mut caller).await?;

    answered_ok(&done)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_result_recorded_by_a_responder_of_the_callers_own_node_answers_the_caller_before_the_notification_of_the_call_reaches_the_node()
-> Test {
    let cluster = cluster_with(options(POLL_OUT_OF_REACH)).await?;
    let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
    let HeldOnTheCallersOwnNode {
        mut responder,
        mut caller,
        launch,
    } = held_on_the_callers_own_node(&cluster, "woken-before-notified").await?;
    interventions.hold_delivery_of_calls(&launch)?;

    responder.release("held").await?;
    let done = final_of(&mut caller).await?;

    answered_ok(&done)
}
