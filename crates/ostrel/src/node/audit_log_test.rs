use std::num::NonZeroU32;

use ostrel_backend::types::AuditFilter;
use ostrel_backend::{Backend, Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_proto::identifiers::Ts;

use super::*;
use crate::node::node_started::node_started;
use ostrel_proto::identifiers::NodeId;

const MINIMAL: &str = "cluster:\n  name: test\nbackend:\n  kind: memory\nlisteners:\n  - name: internal\n    kind: grpc\n    bind: 0.0.0.0:7700\n";

async fn started_with(yaml: &str) -> Vec<String> {
    let config = ClusterConfig::from_yaml(yaml).expect("the test config parses");
    let clock = Arc::new(ManualClock::new(
        Ts::try_from(1_767_225_600_000_000).unwrap(),
    ));
    let backend: &'static MemoryBackend = Box::leak(Box::new(MemoryBackend::new(
        Arc::clone(&clock) as Arc<dyn Clock>,
    )));
    let node_clock: &'static NodeClock = Box::leak(Box::new(
        NodeClock::sync(clock as Arc<dyn Clock>, backend)
            .await
            .unwrap(),
    ));
    let log = audit_log(&config, backend, node_clock);

    let canonical = ostrel_config::CanonicalConfig::of(&config).unwrap();
    log.record(node_started("1.2.3", &canonical, NodeId::generate()));
    log.finish(std::future::pending()).await;

    let page = backend
        .audit(
            AuditFilter::default(),
            ostrel_backend::types::Page {
                after: None,
                limit: NonZeroU32::new(10).unwrap(),
            },
        )
        .await
        .unwrap();
    page.items.into_iter().map(|event| event.action).collect()
}

#[tokio::test]
async fn a_memory_node_that_stores_in_the_backend_has_node_started_readable_through_the_backend() {
    assert_eq!(started_with(MINIMAL).await, vec!["node.started"]);
}

#[tokio::test]
async fn a_node_that_does_not_store_in_the_backend_appends_nothing() {
    let config = format!("{MINIMAL}audit:\n  store_in_backend: false\n");

    assert_eq!(started_with(&config).await, Vec::<String>::new());
}
