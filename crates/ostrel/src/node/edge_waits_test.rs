use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use ostrel_backend::{Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_core::node_clock::NodeClock;
use ostrel_edge_grpc::gateway::waits::{Wait, Waits};
use ostrel_proto::identifiers::Ts;

use super::edge_waits;

const SLEEP: Duration = Duration::from_secs(10);

async fn waits_on(local: &Arc<ManualClock>) -> Waits {
    let backend = MemoryBackend::new(Arc::clone(local) as Arc<dyn Clock>);
    let clock: &'static NodeClock = Box::leak(Box::new(
        NodeClock::sync(Arc::clone(local) as Arc<dyn Clock>, &backend)
            .await
            .unwrap(),
    ));
    edge_waits(clock)
}

async fn asleep_until_the_clock_moves(wait: &Wait, local: &ManualClock) {
    let mut sleeping = wait.sleep(SLEEP);
    let polled = std::future::poll_fn(|context| Poll::Ready(sleeping.as_mut().poll(context))).await;
    assert_eq!(
        polled,
        Poll::Pending,
        "the sleep stands while the clock does"
    );
    assert_eq!(
        local.sleepers(),
        1,
        "the sleep is registered with the clock"
    );
    local
        .advance(SLEEP.saturating_sub(Duration::from_micros(1)))
        .unwrap();
    let polled = std::future::poll_fn(|context| Poll::Ready(sleeping.as_mut().poll(context))).await;
    assert_eq!(
        polled,
        Poll::Pending,
        "the sleep stands one microsecond short"
    );
    local.advance(Duration::from_micros(1)).unwrap();
    sleeping.await;
}

#[tokio::test]
async fn the_keepalive_wait_ends_when_the_nodes_clock_reaches_it() {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let waits = waits_on(&local).await;
    asleep_until_the_clock_moves(&waits.keepalive, &local).await;
}

#[tokio::test]
async fn the_claim_wait_ends_when_the_nodes_clock_reaches_it() {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let waits = waits_on(&local).await;
    asleep_until_the_clock_moves(&waits.claim, &local).await;
}

#[tokio::test]
async fn the_attachment_poll_wait_ends_when_the_nodes_clock_reaches_it() {
    let local = Arc::new(ManualClock::new(
        Ts::try_from(1_700_000_000_000_000).unwrap(),
    ));
    let waits = waits_on(&local).await;
    asleep_until_the_clock_moves(&waits.attachment_poll, &local).await;
}
