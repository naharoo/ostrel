//! A node asked to stop, and a Backend that stops answering.

use std::time::Duration;

use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::node_config::Timing;
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};

use crate::support::{
    Test, accepted, cluster_serving_contracts, cluster_with, invoice_of, issue_call, options,
};

/// Shorter than the time a node waits for the answer of one Backend command.
const SHORT_OUTAGE: Duration = Duration::from_secs(1);
const LONG_CALL_TIMEOUT: Duration = Duration::from_secs(120);

#[tokio::test(flavor = "multi_thread")]
async fn sigint_drains_a_node_as_sigterm_does_and_its_caller_moves_to_another_node_and_gets_the_result()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let in_front_of_caller = Proxy::start(vec![cluster.data_address(0)]).await?;
    let mut responder = cluster.responder(1, "warehouse", 4)?;
    let caller = cluster.client_of(&in_front_of_caller.endpoint()).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-sigint");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL_TIMEOUT)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    cluster.nodes[0].interrupt()?;
    in_front_of_caller.point_at(vec![cluster.data_address(2)]);
    until("the interrupted node refusing readiness", GRACE, || async {
        (cluster.nodes[0].ready_status().await != Some(200)).then_some(())
    })
    .await?;
    responder.release("held").await?;
    let completion = bounded("the result", GRACE * 3, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    let drain_timeout = cluster.timing().drain_timeout;
    let exit = cluster.nodes[0]
        .exited_within(drain_timeout + GRACE)
        .await?;
    assert_eq!(exit.code(), Some(0));
    Ok(())
}

fn short_lease() -> ClusterOptions {
    ClusterOptions {
        timing: Timing {
            lease_ttl: Duration::from_secs(6),
            ..Timing::default()
        },
        ..options(3)
    }
}

async fn until_every_node_is(cluster: &Cluster, ready: bool) -> Test {
    until(
        "every node's readiness",
        Duration::from_secs(30),
        || async {
            for node in &cluster.nodes {
                if (node.ready_status().await == Some(200)) != ready {
                    return None;
                }
            }
            Some(())
        },
    )
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_survives_a_redis_that_stops_answering_for_less_than_a_lease_and_ends_ok() -> Test {
    let cluster = cluster_with(short_lease()).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-paused");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL_TIMEOUT)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    cluster.redis.pause().await?;
    tokio::time::sleep(SHORT_OUTAGE).await;
    cluster.redis.unpause().await?;
    responder.release("held").await?;
    let completion = bounded("the result", GRACE * 3, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    assert_eq!(responder.count(&format!("started {order}")), 1);
    until_every_node_is(&cluster, true).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_redis_that_stops_answering_for_longer_than_a_lease_takes_every_nodes_readiness_down_and_back_and_the_cluster_serves_a_new_call_afterwards()
-> Test {
    let cluster = cluster_with(short_lease()).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let lease_ttl = cluster.timing().lease_ttl;

    cluster.redis.pause().await?;
    until_every_node_is(&cluster, false).await?;
    let alive_while_paused = cluster.nodes[0].live_status().await;
    tokio::time::sleep(lease_ttl).await;
    cluster.redis.unpause().await?;
    until_every_node_is(&cluster, true).await?;
    cluster.until_serving(&caller).await?;
    let served = caller
        .call(issue_call("after-the-outage", LONG_CALL_TIMEOUT)?)
        .await;

    assert_eq!(alive_while_paused, Some(200));
    assert_eq!(invoice_of(served)?, invoice_number("after-the-outage"));
    assert_eq!(responder.count("started after-the-outage"), 1);
    Ok(())
}
