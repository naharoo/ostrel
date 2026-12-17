//! What a party is told while a node is still on connections to a primary Sentinel replaced (M7c, decision 31): a
//! read the node makes is made once more on a fresh connection and the party is never told `INTERNAL` for it, and a
//! result a Responder reports while the primary is lost is delivered again after the backoff of the Responder and
//! not at its next heartbeat.
//!
//! The scenarios of `m6_acceptance` allow a refusal on each connection of the pool; the first of these allows none
//! for a read.

use std::time::Duration;

use ostrel_e2e::wait::GRACE;
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::ostrel::gateway::v1::CallState as WireState;

use crate::m6_acceptance::{
    a_result_reported_in_an_outage_is_recorded_once, cluster_behind_sentinels, read_call,
};
use crate::support::Test;
use crate::support::{LONG_CALL, accepted, issue_call};

/// The first read of the call each node is asked for after the Sentinels promoted the replica of a primary that was
/// killed is answered, by every node. The node's own repeat of a failed read is pinned by the unit tests of
/// `backend_read`: in this harness the nodes' connections have been replaced by the time the promotion is seen, so
/// removing the repeat does not change what this scenario sees, and it asserts what the done-when asks of a party
/// (no `INTERNAL` for a read right after a failover) and not the mechanism.
#[tokio::test(flavor = "multi_thread")]
async fn a_read_of_a_call_right_after_the_sentinels_promote_the_replica_is_answered_at_the_first_asking_by_every_node()
-> Test {
    let cluster = cluster_behind_sentinels().await?;
    let replica = cluster.replica.as_ref().ok_or("a replica")?;
    let sentinels = cluster.sentinels.as_ref().ok_or("Sentinels")?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("read-after-the-promotion");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    handle.detach().await;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    cluster.redis.until_replicated(GRACE).await?;

    cluster.redis.kill().await?;
    sentinels
        .until_primary_is(replica.bridge_address().await?, GRACE * 3)
        .await?;

    for node in 0..cluster.nodes.len() {
        let read = read_call(&cluster, node, call_id).await?;
        let status = read.map_err(|refused| {
            format!("node {node} refused the first read after the promotion: {refused:?}")
        })?;
        assert_eq!(status.state(), WireState::Running, "node {node}");
    }
    responder.release("held").await?;
    Ok(())
}

/// The heartbeat of the Responder is five minutes, which no wait of a scenario that ends in seconds reaches: the
/// result that was refused is delivered again by the Responder's backoff.
#[tokio::test(flavor = "multi_thread")]
async fn a_result_refused_during_a_failover_is_delivered_again_within_the_backoff_and_not_at_the_heartbeat()
-> Test {
    a_result_reported_in_an_outage_is_recorded_once(Duration::from_mins(5)).await
}
