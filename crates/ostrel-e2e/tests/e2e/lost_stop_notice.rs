//! A stop notice the node never received still stops the attempt: the handler is told, with the reason, by the
//! answer to the responder's next heartbeat. The loss is the node's own, not an intervention it runs on itself:
//! its pub/sub connection to the Backend is cut and the resubscription held while the call is cancelled, so the
//! notice is published to a channel the node does not hold.

use ostrel_backend::types::INBOX_CAPACITY;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::interference::Interventions;
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::{CancelReason, Completion, OutcomeCode};

use ostrel_e2e::stop_notice;
use ostrel_gateway_proto::identifiers::CallId;

use crate::support::{
    LONGEST_CALL, Test, accepted, cluster_with, create_call, on_a_manual_clock,
    with_tokens_out_of_reach_of_the_clock,
};

const NODES: usize = 3;
const RESPONDER_NODE: usize = 1;
const CALLER_NODE: usize = 0;
const NODE_CHANNELS: &str = "*node:*";
const CONTRACTS_CHANNEL: &str = "*contracts*";
/// The sequence of the change of the contracts published after everything else, which no real change has.
const SENTINEL_SEQ: u64 = 999_999;
const CANCEL_REASON: &str = "no longer wanted";
/// More stop notices than the inbox of a subscription holds, so that the oldest is dropped.
const NOTICES_PAST_THE_INBOX: u32 = 1100;

fn options() -> ClusterOptions {
    let mut manual = on_a_manual_clock(NODES);
    manual.extra.redis_relay = true;
    with_tokens_out_of_reach_of_the_clock(manual)
}

fn options_to_interfere() -> ClusterOptions {
    let mut manual = on_a_manual_clock(NODES);
    manual.extra.interference = true;
    with_tokens_out_of_reach_of_the_clock(manual)
}

fn contains(chunk: &[u8], needle: &[u8]) -> bool {
    chunk.windows(needle.len()).any(|window| window == needle)
}

/// The command that subscribes to a node's channel, which a node sends once as it starts and again each time its
/// pub/sub connection reopens.
fn subscribes_to_a_node_channel(command: &[u8]) -> bool {
    contains(command, b"$9\r\nSUBSCRIBE\r\n") && contains(command, b"node:")
}

fn relay(cluster: &Cluster) -> Result<&Proxy, String> {
    cluster
        .node(RESPONDER_NODE)
        .backend_relay()
        .ok_or_else(|| "the responder's node has no relay to Redis".to_owned())
}

async fn node_channels_subscribed(cluster: &Cluster, wanted: usize) -> Test {
    until("the node channels subscribed", GRACE, || async {
        let listed = cluster
            .redis
            .subscribed_channels(NODE_CHANNELS)
            .await
            .ok()?;
        (listed.len() == wanted).then_some(())
    })
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_notice_published_while_the_node_is_resubscribing_is_lost_and_the_next_heartbeat_stops_the_handler_with_the_reason()
-> Test {
    let cluster = cluster_with(options()).await?;
    let mut responder = cluster.responder(RESPONDER_NODE, "warehouse", 2)?;
    let caller = cluster.client(CALLER_NODE).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::AfterCancelled("held".to_owned()).order_id("lost-in-a-gap");
    let call = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    node_channels_subscribed(&cluster, NODES).await?;

    let relay = relay(&cluster)?;
    relay.hold_from_redis_command(subscribes_to_a_node_channel);
    relay.cut_connections();
    bounded("the resubscription held", GRACE, relay.until_holding()).await?;
    node_channels_subscribed(&cluster, NODES - 1).await?;
    call.cancel(CancelReason::try_from(CANCEL_REASON.to_owned())?)
        .await?;
    relay.release();
    node_channels_subscribed(&cluster, NODES).await?;
    responder
        .event(
            "the handler told of the cancel by the heartbeat",
            &format!("cancelled {order}"),
            GRACE,
        )
        .await?;
    responder
        .event(
            "the handler told why it was stopped",
            &format!("stopped {order}: the call was cancelled: {CANCEL_REASON}"),
            GRACE,
        )
        .await?;
    responder.release("held").await?;

    let ended = bounded("the cancelled call ending", GRACE, call.result()).await?;
    let Completion::Failed(failure) = ended else {
        return Err(format!("the cancelled call was expected to fail: {ended:?}").into());
    };
    assert_eq!(failure.code(), OutcomeCode::Cancelled);
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

/// Publishes a change of the contracts after everything else and waits for the node to report it: the hub reads
/// its pub/sub connection in order, so what was published before it is in the subscriptions' inboxes by then.
async fn until_the_hub_has_read_all_that_was_published(
    cluster: &Cluster,
    interventions: &Interventions,
    launch: &str,
) -> Test {
    let [contracts] =
        <[String; 1]>::try_from(cluster.redis.subscribed_channels(CONTRACTS_CHANNEL).await?)
            .map_err(|listed| format!("one channel of the contracts was expected: {listed:?}"))?;
    cluster
        .redis
        .publish_repeatedly(&contracts, &stop_notice::contracts_changed(SENTINEL_SEQ), 1)
        .await?;
    interventions
        .until_acknowledged(launch, &format!("reached ContractsChanged {SENTINEL_SEQ}"))
        .await?;
    Ok(())
}

/// The node's inbox for its own channel is held while the call is cancelled and then more stop notices than the
/// inbox holds are published for calls no node runs: the notice of the cancel, the oldest, is dropped by the
/// inbox. The subscription reports each notice it then delivers, so the scenario reads that the newest notice
/// was delivered, after which the notice of the cancel can no longer come, and that it did not. The hold is
/// released only once the node's hub has taken in everything published: a change of the contracts published
/// last, on a subscription no hold keeps back, is reached after the hub has read what came before it.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_notice_the_inbox_dropped_when_it_overflowed_is_lost_and_the_next_heartbeat_stops_the_handler_with_the_reason()
-> Test {
    let cluster = cluster_with(options_to_interfere()).await?;
    let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
    let mut responder = cluster.responder(RESPONDER_NODE, "warehouse", 2)?;
    let caller = cluster.client(CALLER_NODE).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::AfterCancelled("held".to_owned()).order_id("lost-in-an-overflow");
    let call = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    node_channels_subscribed(&cluster, NODES).await?;
    let launch = cluster
        .nodes
        .get(RESPONDER_NODE)
        .ok_or("the responder's node is no node")?
        .launch_token()
        .to_owned();
    let channels = cluster.redis.subscribed_channels(NODE_CHANNELS).await?;
    let call_id = call.call_id().to_string();
    let (junk, newest) = (
        CallId::generate().to_string(),
        CallId::generate().to_string(),
    );
    interventions.report_cancels(&launch)?;
    interventions.report_contracts_changed(&launch)?;
    interventions.hold_delivery(&launch)?;
    for channel in &channels {
        cluster
            .redis
            .publish_repeatedly(
                channel,
                &stop_notice::payload(&junk, "an earlier notice"),
                1,
            )
            .await?;
    }
    interventions
        .until_acknowledged(&launch, "held notifications")
        .await?;

    call.cancel(CancelReason::try_from(CANCEL_REASON.to_owned())?)
        .await?;
    for channel in &channels {
        cluster
            .redis
            .publish_repeatedly(
                channel,
                &stop_notice::payload(&junk, "a later notice"),
                NOTICES_PAST_THE_INBOX,
            )
            .await?;
        cluster
            .redis
            .publish_repeatedly(channel, &stop_notice::payload(&newest, "the newest"), 1)
            .await?;
    }
    until_the_hub_has_read_all_that_was_published(&cluster, &interventions, &launch).await?;
    interventions.release_delivery(&launch)?;
    interventions
        .until_acknowledged(&launch, &format!("reached CancelAttempt {newest}"))
        .await?;
    let reached = interventions.acknowledged(&launch)?;
    responder
        .event(
            "the handler told of the cancel by the heartbeat",
            &format!("cancelled {order}"),
            GRACE,
        )
        .await?;
    responder
        .event(
            "the handler told why it was stopped",
            &format!("stopped {order}: the call was cancelled: {CANCEL_REASON}"),
            GRACE,
        )
        .await?;
    responder.release("held").await?;

    let ended = bounded("the cancelled call ending", GRACE, call.result()).await?;
    let Completion::Failed(failure) = ended else {
        return Err(format!("the cancelled call was expected to fail: {ended:?}").into());
    };
    assert_eq!(failure.code(), OutcomeCode::Cancelled);
    assert!(
        !reached
            .iter()
            .any(|line| line == &format!("reached CancelAttempt {call_id}")),
        "the notice of the cancel reached the node: {call_id}"
    );
    assert_eq!(
        reached
            .iter()
            .filter(|line| line.starts_with("reached CancelAttempt "))
            .count(),
        INBOX_CAPACITY,
        "the inbox keeps its newest notices and no more"
    );
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}
