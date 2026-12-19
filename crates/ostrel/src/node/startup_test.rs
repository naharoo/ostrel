use std::io;
use std::sync::Arc;

use ostrel_backend::conformance::{FaultyBackend, Hold};
use ostrel_backend::types::NodeInfo;
use ostrel_backend::{Backend, Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_core::node_lease::NodeLease;
use ostrel_gateway_proto::identifiers::{NodeId, Ts};

use super::*;
use crate::node::serving::{BindFailed, ListenFailed};

fn bind_failed() -> StartupAbort {
    StartupAbort::Bind(BindFailed {
        address: "127.0.0.1:7004".to_owned(),
        source: io::Error::other("address in use"),
    })
}

const BIND_FAILED: &str = "cannot bind 127.0.0.1:7004: address in use";

struct Cluster {
    backend: FaultyBackend<MemoryBackend>,
    clock: Arc<ManualClock>,
}

impl Cluster {
    /// A cluster that lives as long as the process, as the Backend of a node does.
    fn leaked() -> &'static Self {
        let clock = Arc::new(ManualClock::new(
            Ts::try_from(1_800_000_000_000_000).expect("an instant"),
        ));
        Box::leak(Box::new(Self {
            backend: FaultyBackend::new(MemoryBackend::new(Arc::clone(&clock) as Arc<dyn Clock>)),
            clock,
        }))
    }

    fn lease_of(&'static self) -> (&'static NodeLease<'static>, NodeId) {
        let node_id = NodeId::generate();
        let lease = Box::leak(Box::new(NodeLease::new(
            &self.backend,
            &*self.clock,
            NodeInfo {
                node_id,
                version: "0.1.0".to_owned(),
                started_at: Ts::UNIX_EPOCH,
                counts: None,
                lease_ends_at: None,
            },
        )));
        (lease, node_id)
    }

    fn lease(&'static self) -> &'static NodeLease<'static> {
        self.lease_of().0
    }

    /// The nodes of the cluster, read around the faults and the gate.
    async fn node_ids(&self) -> Vec<NodeId> {
        self.backend
            .inner()
            .nodes()
            .await
            .expect("the nodes are listed")
            .into_iter()
            .map(|node| node.node_id)
            .collect()
    }

    async fn nodes(&self) -> usize {
        self.node_ids().await.len()
    }

    /// A start that took the lease of a node of this cluster, and the id of that node.
    async fn took_a_lease(&'static self) -> (Taken, NodeId) {
        let (lease, node_id) = self.lease_of();
        lease.renew().await.expect("the lease is taken");
        let mut taken = Taken::nothing();
        taken.lease(lease);
        (taken, node_id)
    }
}

#[tokio::test]
async fn a_start_that_aborts_after_it_took_its_lease_gives_the_lease_up_and_reports_the_abort() {
    let cluster = Cluster::leaked();
    let lease = cluster.lease();
    lease.renew().await.expect("the lease is taken");
    let mut taken = Taken::nothing();
    taken.lease(lease);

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
async fn a_start_that_cannot_listen_on_a_port_gives_the_lease_up_and_says_which_address() {
    let cluster = Cluster::leaked();
    let (taken, _node_id) = cluster.took_a_lease().await;
    let refused = StartupAbort::Listen(ListenFailed {
        address: "127.0.0.1:7004".to_owned(),
        source: io::Error::other("address in use"),
    });

    let ended = ended(taken, Err(refused)).await;

    assert_eq!(
        ended.err().map(|abort| abort.to_string()),
        Some("cannot listen on 127.0.0.1:7004: address in use".to_owned())
    );
    assert_eq!(
        cluster.nodes().await,
        0,
        "the node is not left in the cluster"
    );
}

#[tokio::test]
async fn a_lease_the_backend_refuses_to_give_up_does_not_replace_the_abort_that_is_reported() {
    let cluster = Cluster::leaked();
    let lease = cluster.lease();
    lease.renew().await.expect("the lease is taken");
    let mut taken = Taken::nothing();
    taken.lease(lease);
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
    let cluster = Cluster::leaked();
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
    let cluster = Cluster::leaked();
    let lease = cluster.lease();
    lease.renew().await.expect("the lease is taken");
    let mut taken = Taken::nothing();
    taken.lease(lease);

    let ended = ended(taken, Ok(Started::Stopped)).await;

    assert_eq!(ended.map_err(|abort| abort.to_string()), Ok(()));
    assert_eq!(cluster.nodes().await, 0);
}

#[tokio::test]
async fn a_node_that_ran_leaves_its_lease_to_the_drain_that_ended_it() {
    let cluster = Cluster::leaked();
    let lease = cluster.lease();
    lease.renew().await.expect("the lease is taken");
    let mut taken = Taken::nothing();
    taken.lease(lease);
    taken.handed_to_drain();

    let ended = ended(taken, Ok(Started::Ran)).await;

    assert_eq!(ended.map_err(|abort| abort.to_string()), Ok(()));
    assert_eq!(cluster.nodes().await, 1, "the start gave nothing up");
}

#[tokio::test]
async fn a_lease_handed_to_the_drain_is_not_given_up_by_an_abort_after_it() {
    let cluster = Cluster::leaked();
    let lease = cluster.lease();
    lease.renew().await.expect("the lease is taken");
    let mut taken = Taken::nothing();
    taken.lease(lease);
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

impl Logs {
    fn messages(&self) -> Vec<String> {
        let written = String::from_utf8(
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
        )
        .expect("the log is text");
        written
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter_map(|line| line["msg"].as_str().map(str::to_owned))
            .collect()
    }

    fn logger(&self) -> impl tracing::Subscriber + Send + Sync + 'static {
        crate::telemetry::json_subscriber(
            tracing_subscriber::filter::LevelFilter::INFO,
            self.clone(),
        )
    }
}

/// Waits, on a condition, until `calls` calls reached the gate, and fails with how many did.
async fn arrived(hold: &Hold, calls: usize) {
    tokio::time::timeout(std::time::Duration::from_secs(10), hold.until_calls(calls))
        .await
        .unwrap_or_else(|_stalled| {
            panic!("{calls} calls never reached the gate, {} did", hold.calls())
        });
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

/// Waits, on a condition, until the cluster holds `nodes` nodes.
async fn until_nodes(cluster: &Cluster, nodes: usize) -> Result<(), usize> {
    let waiting = async {
        loop {
            if cluster.nodes().await == nodes {
                return;
            }
            tokio::task::yield_now().await;
        }
    };
    match tokio::time::timeout(std::time::Duration::from_secs(10), waiting).await {
        Ok(()) => Ok(()),
        Err(_stalled) => Err(cluster.nodes().await),
    }
}

/// Waits, on a condition, until `node` left the cluster, and fails with who is left.
async fn until_gone(cluster: &Cluster, node: NodeId) {
    let waiting = async {
        while cluster.node_ids().await.contains(&node) {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), waiting)
        .await
        .unwrap_or_else(|_stalled| panic!("{node} never left the cluster"));
}

/// Who is in the cluster once no task the test spawned is alive any more: every leave a drop started has
/// ended, whatever order the leaves ran in, so what is left is what the drops did not give up. Nothing but a
/// drop spawns a task in these tests.
async fn left_once_every_spawned_leave_ended(cluster: &Cluster) -> Vec<NodeId> {
    until_no_spawned_task_is_alive().await;
    cluster.node_ids().await
}

/// Waits, on a condition, until every task spawned on this runtime has ended, so that what it would have
/// done is done and what it would not have done can be read as absent.
async fn until_no_spawned_task_is_alive() {
    let idle = async {
        while tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks()
            > 0
        {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), idle)
        .await
        .unwrap_or_else(|_stalled| panic!("a spawned task never ended"));
}

#[tokio::test]
async fn a_start_that_is_dropped_after_it_took_its_lease_gives_the_lease_up() {
    let cluster = Cluster::leaked();
    let (taken, node) = cluster.took_a_lease().await;
    let hold = cluster.backend.faults().hold_calls();

    drop(taken);
    arrived(&hold, 1).await;

    assert_eq!(
        cluster.node_ids().await,
        vec![node],
        "the leave is held, so the node is still there"
    );
    hold.release();
    until_gone(cluster, node).await;
    assert_eq!(cluster.node_ids().await, Vec::<NodeId>::new());
    assert_eq!(hold.calls(), 1);
}

#[tokio::test]
async fn a_start_that_is_dropped_before_it_took_a_lease_gives_nothing_up() {
    let cluster = Cluster::leaked();
    let (other, other_node) = cluster.lease_of();
    other.renew().await.expect("another node's lease is taken");

    drop(Taken::nothing());

    assert_eq!(
        left_once_every_spawned_leave_ended(cluster).await,
        vec![other_node]
    );
}

#[tokio::test]
async fn a_start_dropped_after_it_handed_its_lease_to_the_drain_gives_nothing_up() {
    let cluster = Cluster::leaked();
    let (mut taken, node) = cluster.took_a_lease().await;
    taken.handed_to_drain();

    drop(taken);

    assert_eq!(
        left_once_every_spawned_leave_ended(cluster).await,
        vec![node]
    );
}

#[tokio::test]
async fn a_start_that_ended_gives_its_lease_up_once() {
    let cluster = Cluster::leaked();
    let (taken, node) = cluster.took_a_lease().await;
    cluster.backend.faults().make_unavailable(1);

    let ended = ended(taken, Err(bind_failed())).await;

    assert_eq!(
        ended.err().map(|abort| abort.to_string()),
        Some(BIND_FAILED.to_owned())
    );
    assert_eq!(
        left_once_every_spawned_leave_ended(cluster).await,
        vec![node],
        "the refused leave was not repeated by the drop of the start"
    );
}

#[test]
fn a_start_dropped_where_no_runtime_runs_leaves_the_lease_and_says_so() {
    let cluster = Cluster::leaked();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let (taken, node) = runtime.block_on(cluster.took_a_lease());
    let logs = Logs::default();

    crate::test_support::with_logger(logs.logger(), || drop(taken));

    assert_eq!(runtime.block_on(cluster.node_ids()), vec![node]);
    assert_eq!(
        logs.messages(),
        vec!["a start ended where no runtime runs, so its lease is left to expire"]
    );
}

#[test]
fn a_start_dropped_on_a_runtime_that_ends_before_the_leave_ran_leaves_the_lease() {
    let cluster = Cluster::leaked();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let (taken, node) = runtime.block_on(cluster.took_a_lease());
    let logs = Logs::default();

    crate::test_support::with_logger(logs.logger(), || {
        runtime.block_on(async { drop(taken) });
    });
    drop(runtime);

    let reader = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    assert_eq!(reader.block_on(cluster.node_ids()), vec![node]);
    assert_eq!(logs.messages(), Vec::<String>::new());
}

#[tokio::test]
async fn a_start_that_gave_its_lease_up_says_so() {
    use tracing::instrument::WithSubscriber as _;

    let cluster = Cluster::leaked();
    let lease = cluster.lease();
    lease.renew().await.expect("the lease is taken");
    let mut taken = Taken::nothing();
    taken.lease(lease);
    let logs = Logs::default();
    let logger = crate::telemetry::json_subscriber(
        tracing_subscriber::filter::LevelFilter::INFO,
        logs.clone(),
    );

    ended(taken, Err(bind_failed()))
        .with_subscriber(logger)
        .await
        .expect_err("the abort is reported");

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
    assert_eq!(messages, vec!["this node gave its lease up"]);
}

#[tokio::test]
async fn a_start_dropped_while_its_lease_is_being_given_back_still_gives_it_back() {
    let cluster = Cluster::leaked();
    let (taken, _node) = cluster.took_a_lease().await;
    let hold = cluster.backend.faults().hold_calls();
    let mut ending = Box::pin(ended(taken, Err(bind_failed())));

    tokio::select! {
        biased;
        _ = &mut ending => panic!("the leave answered while it was held"),
        () = arrived(&hold, 1) => {}
    }
    drop(ending);
    arrived(&hold, 2).await;
    hold.release();

    assert_eq!(until_nodes(cluster, 0).await, Ok(()));
}

#[tokio::test]
async fn a_lease_given_back_by_a_dropped_start_is_logged_where_the_start_was_dropped() {
    use tracing::instrument::WithSubscriber as _;

    let cluster = Cluster::leaked();
    let (taken, _node) = cluster.took_a_lease().await;
    let logs = Logs::default();

    async move { drop(taken) }
        .with_subscriber(logs.logger())
        .await;
    until_no_spawned_task_is_alive().await;

    assert_eq!(logs.messages(), vec!["this node gave its lease up"]);
}

#[test]
fn a_start_with_no_stop_asked_for_stops_at_no_step() {
    let mut shutdown = std::pin::pin!(std::future::pending::<()>());
    let mut checkpoints = Checkpoints::new(shutdown.as_mut(), None);

    let stops: Vec<bool> = StartStep::ALL
        .iter()
        .map(|step| checkpoints.stop_at(*step))
        .collect();

    assert_eq!(stops, vec![false; StartStep::ALL.len()]);
}

#[test]
fn a_start_told_to_stop_at_a_step_stops_at_that_step_alone() {
    for named in StartStep::ALL {
        let mut shutdown = std::pin::pin!(std::future::pending::<()>());
        let mut checkpoints = Checkpoints::new(shutdown.as_mut(), Some(named));

        let stops: Vec<StartStep> = StartStep::ALL
            .into_iter()
            .filter(|step| checkpoints.stop_at(*step))
            .collect();

        assert_eq!(stops, vec![named]);
    }
}

#[test]
fn a_start_whose_shutdown_was_asked_for_stops_at_every_step() {
    let mut shutdown = std::pin::pin!(std::future::poll_fn(|_cx| std::task::Poll::Ready(())));
    let mut checkpoints = Checkpoints::new(shutdown.as_mut(), None);

    let stops: Vec<bool> = StartStep::ALL
        .iter()
        .map(|step| checkpoints.stop_at(*step))
        .collect();

    assert_eq!(stops, vec![true; StartStep::ALL.len()]);
}

const NOT_STORED: &str =
    "the audit record was not stored in the Backend; its log line is its only copy";

/// An audit log on the Backend of `cluster` whose first append waits at the returned gate, with one record
/// queued and its append arrived there.
async fn audit_held_mid_append(cluster: &'static Cluster) -> (Arc<AuditLog>, Arc<Hold>) {
    let hold = cluster.backend.faults().hold_audit_appends();
    let now: ostrel_core::audit::AuditClock = Arc::new(|| Some(Ts::UNIX_EPOCH));
    let log = Arc::new(AuditLog::stored_in(&cluster.backend, now));
    let config = ostrel_config::ClusterConfig::from_yaml(
        "cluster:\n  name: test\nbackend:\n  kind: memory\nlisteners:\n  - name: internal\n    kind: grpc\n    bind: 0.0.0.0:7700\n",
    )
    .expect("the test config parses");
    let canonical = ostrel_config::CanonicalConfig::of(&config).expect("it renders");
    log.record(crate::node::node_started::node_started(
        "1.2.3",
        &canonical,
        NodeId::generate(),
    ));
    arrived(&hold, 1).await;
    (log, hold)
}

async fn not_stored_lines_after(outcome: Result<Started, StartupAbort>) -> Vec<String> {
    use tracing::instrument::WithSubscriber as _;

    let logs = Logs::default();
    let finishing = async {
        let cluster = Cluster::leaked();
        let (log, _held) = audit_held_mid_append(cluster).await;
        let mut taken = Taken::nothing();
        taken.audit(log);
        drop(ended(taken, outcome).await);
    };
    finishing.with_subscriber(logs.logger()).await;

    logs.messages()
        .into_iter()
        .filter(|message| message == NOT_STORED)
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_start_that_was_stopped_finishes_the_audit_log_and_reports_the_record_it_could_not_append()
 {
    assert_eq!(
        not_stored_lines_after(Ok(Started::Stopped)).await,
        vec![NOT_STORED.to_owned()]
    );
}

#[tokio::test(start_paused = true)]
async fn a_start_that_aborted_finishes_the_audit_log_and_reports_the_record_it_could_not_append() {
    assert_eq!(
        not_stored_lines_after(Err(bind_failed())).await,
        vec![NOT_STORED.to_owned()]
    );
}
