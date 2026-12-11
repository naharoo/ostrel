//! A stop notice the node never received still stops the attempt: the handler is told, with the reason, by the
//! answer to the responder's next heartbeat. The loss is the node's own, not an intervention it runs on itself:
//! its pub/sub connection to the Backend is cut and the resubscription held while the call is cancelled, so the
//! notice is published to a channel the node does not hold.

use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::{CancelReason, Completion, OutcomeCode};

use crate::support::{
    LONGEST_CALL, Test, accepted, cluster_with, create_call, on_a_manual_clock,
    with_tokens_out_of_reach_of_the_clock,
};

const NODES: usize = 3;
const RESPONDER_NODE: usize = 1;
const CALLER_NODE: usize = 0;
const NODE_CHANNELS: &str = "*node:*";
const CANCEL_REASON: &str = "no longer wanted";

fn options() -> ClusterOptions {
    let mut manual = on_a_manual_clock(NODES);
    manual.extra.redis_relay = true;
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
        .redis_relay()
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
