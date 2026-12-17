//! What a party is told while a node is still on connections to a primary Sentinel replaced (M7c, decision 31): a
//! read the node makes is made once more on the next connection of its pool, and a result a Responder reports while
//! the primary is lost is delivered again after the backoff of the Responder and not at its next heartbeat.
//!
//! The scenarios of `m6_acceptance` allow a refusal on each connection of the pool; the first of these allows one
//! for every two connections, which is what the repeat of a read can achieve (ADR 0623: a repeat that lands on
//! another replaced connection fails too). The repeat itself is pinned by the unit tests of `backend_read` and
//! `attachments`: the connections of the nodes of this harness are replaced before the first probe, so removing the
//! repeat does not change what a scenario here sees.

use std::time::Duration;

use crate::m6_acceptance::{
    POOL, Probe, a_result_reported_in_an_outage_is_recorded_once, probes_after_a_failover,
};
use crate::support::Test;

/// What a party asking for the status of a call is told by a node whose connections to the primary a failover
/// replaced. A node makes the read once more on the connection the pool takes next, and a pool of `POOL` slots that
/// all point at the replaced primary can fail that one too: a refused read has spent two slots, so at most
/// `POOL / 2` of the first `POOL` reads of a node are refused, and none after them. Without the repeat each of the
/// first `POOL` reads is refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_read_of_a_call_after_a_failover_is_refused_at_most_once_for_every_two_connections_of_the_pool_and_never_after_them()
-> Test {
    let answers = probes_after_a_failover(Probe::GetCall).await?;

    for (node, node_answers) in answers.iter().enumerate() {
        let (first, last) = node_answers.split_at(POOL as usize);
        assert!(
            first.iter().flatten().count() <= POOL as usize / 2,
            "node {node}: {node_answers:?}"
        );
        assert_eq!(
            last.iter().flatten().collect::<Vec<_>>(),
            Vec::<&String>::new(),
            "node {node}: {node_answers:?}"
        );
    }
    Ok(())
}

/// The heartbeat of the Responder is five minutes, which no wait of a scenario that ends in seconds reaches: the
/// result that was refused is delivered again by the Responder's backoff.
#[tokio::test(flavor = "multi_thread")]
async fn a_result_refused_during_a_failover_is_delivered_again_within_the_backoff_and_not_at_the_heartbeat()
-> Test {
    a_result_reported_in_an_outage_is_recorded_once(Duration::from_mins(5)).await
}
