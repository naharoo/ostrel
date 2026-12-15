//! A no-wait stream dispatched to the only Responder that serves its op, while that Responder holds a stream on
//! its one credit. The Responder runs on the cluster's manual clock, so its heartbeat renews its registration
//! only when a scenario moves the clock: until then the Backend still holds the credit it advertised, and the
//! stream waits in the queue.

use ostrel_e2e::wait::GRACE;
use ostrel_testkit::example_contract;

use crate::m6_acceptance::{scraped, until_every_node_sampled_after_moving_by_its_interval};
use crate::support::{Test, cluster_with, retry_policy, retrying};

const WATCH: &str = "acme.orders.v1.Feed/Watch";
const FEEDERS: &str = "feeders";
/// How many moves of the clock by the sampler's interval the nodes get to sample the change.
const MOVES_TO_SAMPLE: usize = 6;

fn watch_of(order_id: &str) -> example_contract::pb::CancelOrderRequest {
    example_contract::pb::CancelOrderRequest {
        order_id: order_id.to_owned(),
    }
}

/// The depth of the queue of the feeders' stream, summed over the scrapes.
fn queue_depth(scrapes: &[String]) -> f64 {
    scrapes
        .iter()
        .map(|text| {
            ostrel_e2e::metrics::sum(
                &ostrel_e2e::metrics::parse(text),
                "ostrel_queue_depth",
                &[("op", WATCH), ("group", FEEDERS)],
            )
        })
        .sum()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_dispatched_while_no_heartbeat_renewed_the_credit_of_the_held_one_waits_in_the_queue()
-> Test {
    let cluster = cluster_with(retrying(2, retry_policy())).await?;
    let caller = cluster.client(0).await?;
    let feeder = cluster.feed_responder_on_the_manual_clock(1, FEEDERS, 1)?;
    feeder.until_ready(GRACE).await?;
    let feed = example_contract::FeedClient::new(&caller);
    let _holding = feed.watch(watch_of("forever")).await?;
    feeder
        .event("the held stream starting", "started forever", GRACE)
        .await?;

    let _queued = feed.watch(watch_of("forever")).await?;

    let mut depth = 0.0;
    for _ in 0..MOVES_TO_SAMPLE {
        until_every_node_sampled_after_moving_by_its_interval(&cluster).await?;
        depth = queue_depth(&scraped(&cluster).await?);
        if depth > 0.0 {
            break;
        }
    }
    assert!(
        (depth - 1.0).abs() < f64::EPSILON,
        "the queue depth is {depth}"
    );
    Ok(())
}
