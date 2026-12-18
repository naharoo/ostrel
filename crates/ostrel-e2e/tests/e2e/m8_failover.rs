//! The one more read a node makes when a read of a party fails, end to end: a node whose only connection to the
//! primary a failover replaced answers the first read it is asked, which the node made twice.
//!
//! The harness of `failover_reads` has a pool of several slots and probes a node whose background loops
//! may already have replaced its connections. Here the pool is one slot and the loops of the node that use the
//! Backend sleep on a manual clock nobody moves, so the first read after the failover is the first command the
//! node sends on that slot, and what answers it is the repeat.

use ostrel_backend::types::ExpiryKind;
use ostrel_core::armed_waits::{BACKEND_PROBE_LABEL, NODE_LEASE_HEARTBEAT_LABEL, reaper_label};
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::wait::GRACE;
use ostrel_e2e::warehouse::Behaviour;

use crate::m6_acceptance::{Probe, probed};
use crate::support::{
    LONG_CALL, Test, accepted, issue_call, on_a_manual_clock, with_contracts,
    with_tokens_out_of_reach_of_the_clock,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_read_of_a_call_on_a_pool_of_one_slot_the_failover_replaced_is_answered_by_the_repeat_and_not_refused()
-> Test {
    let mut cluster_options = with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(1));
    cluster_options.extra.redis_pool_size = Some(1);
    let cluster = with_contracts(Cluster::start_behind_sentinels(cluster_options).await?).await?;
    let replica = cluster.replica.as_ref().ok_or("a replica")?;
    let sentinels = cluster.sentinels.as_ref().ok_or("Sentinels")?;
    let clients = [cluster.client(0).await?];
    let order = Behaviour::Answer.order_id("kept-through-the-failover");
    let handle = accepted(&clients[0], issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    handle.detach().await;
    cluster.redis.until_replicated(GRACE).await?;

    sentinels.start_failover().await?;
    sentinels
        .until_primary_is(replica.bridge_address().await?, GRACE * 3)
        .await?;
    cluster.redis.until_a_replica(GRACE * 3).await?;
    for kind in ExpiryKind::ALL {
        cluster
            .until_asleep(0, &reaper_label(kind).to_string())
            .await?;
    }
    for label in [NODE_LEASE_HEARTBEAT_LABEL, BACKEND_PROBE_LABEL] {
        cluster.until_asleep(0, label).await?;
    }

    let first = probed(&cluster, &clients, 0, call_id, Probe::GetCall, 0).await?;

    assert_eq!(first, None, "the read the node repeated was refused");
    Ok(())
}
