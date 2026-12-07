use std::io;
use std::sync::Arc;

use ostrel_backend::conformance::FaultyBackend;
use ostrel_backend::types::NodeInfo;
use ostrel_backend::{Backend, Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_core::node_lease::NodeLease;
use ostrel_proto::identifiers::{NodeId, Ts};

use super::*;
use crate::node::serving::BindFailed;

fn bind_failed() -> StartupAbort {
    StartupAbort::Bind(BindFailed {
        address: "127.0.0.1:7004".to_owned(),
        source: io::Error::other("address in use"),
    })
}

const BIND_FAILED: &str = "cannot bind 127.0.0.1:7004: address in use";

struct Cluster {
    backend: FaultyBackend<MemoryBackend>,
}

impl Cluster {
    fn new() -> Self {
        let clock = Arc::new(ManualClock::new(
            Ts::try_from(1_800_000_000_000_000).expect("an instant"),
        ));
        Self {
            backend: FaultyBackend::new(MemoryBackend::new(clock as Arc<dyn Clock>)),
        }
    }

    fn lease(&self) -> NodeLease<'_> {
        NodeLease::new(
            &self.backend,
            NodeInfo {
                node_id: NodeId::generate(),
                version: "0.1.0".to_owned(),
                started_at: Ts::UNIX_EPOCH,
            },
        )
    }

    async fn nodes(&self) -> usize {
        self.backend
            .nodes()
            .await
            .expect("the nodes are listed")
            .len()
    }
}

#[tokio::test]
async fn a_start_that_aborts_after_it_took_its_lease_gives_the_lease_up_and_reports_the_abort() {
    let cluster = Cluster::new();
    let lease = cluster.lease();
    lease.renew().await.expect("the lease is taken");
    let mut taken = Taken::nothing();
    taken.lease(&lease);

    let ended = ended(taken, Err(bind_failed())).await;

    assert_eq!(
        ended.err().map(|abort| abort.to_string()),
        Some(BIND_FAILED.to_owned())
    );
    assert_eq!(
        cluster.nodes().await,
        0,
        "the node is not left in the cluster"
    );
}

#[tokio::test]
async fn a_lease_the_backend_refuses_to_give_up_does_not_replace_the_abort_that_is_reported() {
    let cluster = Cluster::new();
    let lease = cluster.lease();
    lease.renew().await.expect("the lease is taken");
    let mut taken = Taken::nothing();
    taken.lease(&lease);
    cluster.backend.faults().make_unavailable(1);

    let ended = ended(taken, Err(bind_failed())).await;

    assert_eq!(
        ended.err().map(|abort| abort.to_string()),
        Some(BIND_FAILED.to_owned())
    );
    assert_eq!(cluster.nodes().await, 1, "the refused leave left the lease");
}

#[tokio::test]
async fn a_start_that_aborts_before_it_took_a_lease_reports_the_abort_and_gives_nothing_up() {
    let cluster = Cluster::new();
    let other = cluster.lease();
    other.renew().await.expect("another node's lease is taken");

    let ended = ended(Taken::nothing(), Err(bind_failed())).await;

    assert_eq!(
        ended.err().map(|abort| abort.to_string()),
        Some(BIND_FAILED.to_owned())
    );
    assert_eq!(
        cluster.nodes().await,
        1,
        "a lease this start did not take stays"
    );
}

#[tokio::test]
async fn a_start_that_was_stopped_gives_its_lease_up_and_ends_without_an_error() {
    let cluster = Cluster::new();
    let lease = cluster.lease();
    lease.renew().await.expect("the lease is taken");
    let mut taken = Taken::nothing();
    taken.lease(&lease);

    let ended = ended(taken, Ok(Started::Stopped)).await;

    assert_eq!(ended.map_err(|abort| abort.to_string()), Ok(()));
    assert_eq!(cluster.nodes().await, 0);
}

#[tokio::test]
async fn a_node_that_ran_leaves_its_lease_to_the_drain_that_ended_it() {
    let cluster = Cluster::new();
    let lease = cluster.lease();
    lease.renew().await.expect("the lease is taken");
    let mut taken = Taken::nothing();
    taken.lease(&lease);
    taken.handed_to_drain();

    let ended = ended(taken, Ok(Started::Ran)).await;

    assert_eq!(ended.map_err(|abort| abort.to_string()), Ok(()));
    assert_eq!(cluster.nodes().await, 1, "the start gave nothing up");
}

#[tokio::test]
async fn a_lease_handed_to_the_drain_is_not_given_up_by_an_abort_after_it() {
    let cluster = Cluster::new();
    let lease = cluster.lease();
    lease.renew().await.expect("the lease is taken");
    let mut taken = Taken::nothing();
    taken.lease(&lease);
    taken.handed_to_drain();

    let ended = ended(taken, Err(bind_failed())).await;

    assert_eq!(
        ended.err().map(|abort| abort.to_string()),
        Some(BIND_FAILED.to_owned())
    );
    assert_eq!(cluster.nodes().await, 1);
}

#[derive(Clone, Default)]
struct Logs(Arc<std::sync::Mutex<Vec<u8>>>);

impl io::Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl tracing_subscriber::fmt::MakeWriter<'_> for Logs {
    type Writer = Self;

    fn make_writer(&self) -> Self {
        self.clone()
    }
}

#[tokio::test]
async fn a_start_that_was_stopped_says_so_in_one_line() {
    use tracing::instrument::WithSubscriber as _;

    let logs = Logs::default();
    let logger = crate::telemetry::json_subscriber(
        tracing_subscriber::filter::LevelFilter::INFO,
        logs.clone(),
    );

    ended(Taken::nothing(), Ok(Started::Stopped))
        .with_subscriber(logger)
        .await
        .expect("a stopped start is not an error");

    let written = String::from_utf8(
        logs.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone(),
    )
    .expect("the log is text");
    let messages: Vec<String> = written
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|line| line["msg"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(messages, vec!["this node was stopped while it started"]);
}
