use std::sync::Arc;

use ostrel_backend::conformance::FaultyBackend;
use ostrel_backend::{Backend, ShardCount, ShardIndex, ShardedBackend, SlotMap, SystemClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_core::metrics::{BuildInfo, Metrics};
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_values::NodeId;

use super::ShardMetered;

type Shard = ShardMetered<FaultyBackend<MemoryBackend>>;

fn metrics() -> (Arc<Metrics>, NodeId) {
    let node = NodeId::generate();
    let metrics = Metrics::new(
        node,
        true,
        &BuildInfo {
            version: "test",
            protocol: "test",
        },
    );
    (Arc::new(metrics), node)
}

fn router_of(count: u16, metrics: &Arc<Metrics>) -> ShardedBackend<Shard> {
    let shards = (0..count)
        .map(|index| {
            ShardMetered::new(
                FaultyBackend::new(MemoryBackend::new(Arc::new(SystemClock))),
                index,
                Some(Arc::clone(metrics)),
            )
        })
        .collect();
    ShardedBackend::new(SlotMap::new(ShardCount::new(count).unwrap()), shards).unwrap()
}

fn requests(node: NodeId, shard: &str, method: &str) -> String {
    format!(
        "ostrel_backend_requests_seconds_count{{node=\"{node}\",shard=\"{shard}\",method=\"{method}\"}}"
    )
}

#[tokio::test]
async fn a_method_the_shard_answers_is_counted_under_its_index_and_no_other() {
    let (metrics, node) = metrics();
    let router = router_of(2, &metrics);

    router
        .shard(ShardIndex::new(1))
        .unwrap()
        .now()
        .await
        .unwrap();

    let text = metrics.render();
    assert!(
        text.contains(&format!("{} 1", requests(node, "1", "now"))),
        "{text}"
    );
    assert!(!text.contains(&requests(node, "0", "now")), "{text}");
}

#[tokio::test]
async fn a_method_the_shard_failed_is_counted_as_an_error_of_its_kind_under_its_index() {
    let (metrics, node) = metrics();
    let router = router_of(2, &metrics);
    let shard = router.shard(ShardIndex::new(1)).unwrap();
    shard.inner().faults().make_unavailable(1);

    shard.now().await.unwrap_err();

    let text = metrics.render();
    assert!(
        text.contains(&format!(
            "ostrel_backend_errors_total{{node=\"{node}\",shard=\"1\",method=\"now\",kind=\"not_executed\"}} 1"
        )),
        "{text}"
    );
    assert!(
        text.contains(&format!("{} 1", requests(node, "1", "now"))),
        "a failed request is timed as the others are: {text}"
    );
}

#[tokio::test]
async fn a_call_of_the_router_that_asks_every_shard_is_counted_once_under_each() {
    let (metrics, node) = metrics();
    let router = router_of(3, &metrics);
    let op: OpId = "acme.orders.v1.Orders/Create".parse().unwrap();

    router.members(&op, &NodeId::generate()).await.unwrap();

    let text = metrics.render();
    for shard in ["0", "1", "2"] {
        assert!(
            text.contains(&format!("{} 1", requests(node, shard, "members"))),
            "{shard}: {text}"
        );
    }
}
