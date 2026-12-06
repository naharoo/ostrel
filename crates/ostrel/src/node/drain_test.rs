use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ostrel_backend::conformance::FaultyBackend;
use ostrel_backend::types::NodeInfo;
use ostrel_backend::{Backend, Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_config::{BackendKind, ClusterConfig, SecretSource};
use ostrel_core::metrics::{BuildInfo, Metrics};
use ostrel_core::node_clock::NodeClock;
use ostrel_core::node_lease::{LEASE_TTL, NodeLease};
use ostrel_edge_grpc::gateway::drain::Drain;
use ostrel_proto::identifiers::{NodeId, Ts};
use ostrel_registry::ContractRules;
use ostrel_registry::latest_revisions::LatestRevisions;

use super::*;
use crate::config_check::{CheckedConfig, Secrets};
use crate::dev::settings::DevSettings;
use crate::node::readiness::{Readiness, ReadinessCheck};
use crate::node::{Loops, housekeeping_loops};

const SECOND: Duration = Duration::from_secs(1);

fn start() -> Ts {
    Ts::try_from(1_800_000_000_000_000).expect("an instant")
}

fn nothing() -> SecretSource<'static> {
    SecretSource {
        env_var: &|_| None,
        read_file: &|_| Err(io::Error::from(io::ErrorKind::NotFound)),
    }
}

/// A node as `run` assembles it: its Backend and clock leaked, its lease taken, its housekeeping loops the
/// real ones, and a Listener connection that stays open until the test closes it.
struct Node {
    id: NodeId,
    backend: &'static FaultyBackend<MemoryBackend>,
    clock: Arc<ManualClock>,
    config: ClusterConfig,
    readiness: Arc<Readiness>,
    streams: Drain,
    listeners: Switch,
    housekeeping: Switch,
    lease: &'static NodeLease<'static>,
    synced: &'static NodeClock,
    latest: &'static LatestRevisions,
}

impl Node {
    async fn new() -> Self {
        let clock = Arc::new(ManualClock::new(start()));
        let backend: &'static FaultyBackend<MemoryBackend> = Box::leak(Box::new(
            FaultyBackend::new(MemoryBackend::new(Arc::clone(&clock) as Arc<dyn Clock>)),
        ));
        let node_clock: &'static NodeClock = Box::leak(Box::new(
            NodeClock::sync(Arc::clone(&clock) as Arc<dyn Clock>, backend)
                .await
                .expect("the in-memory backend answers"),
        ));
        let node_id = NodeId::generate();
        let lease: &'static NodeLease<'static> = Box::leak(Box::new(NodeLease::new(
            backend,
            NodeInfo {
                node_id,
                version: "0.1.0".to_owned(),
                started_at: start(),
            },
        )));
        lease.renew().await.expect("the lease is taken");
        let checked = CheckedConfig::of(DevSettings::built_in().config, Secrets::Skip, &nothing())
            .expect("the dev config holds");
        let rules = Arc::new(ContractRules::new(
            checked.policy,
            checked.cel,
            checked.config.listeners.clone(),
        ));
        let latest: &'static LatestRevisions =
            Box::leak(Box::new(LatestRevisions::new(Arc::clone(&rules))));
        let readiness = Arc::new(Readiness::starting());
        for check in ReadinessCheck::ALL {
            readiness.satisfy(check);
        }
        Self {
            id: node_id,
            backend,
            clock,
            config: checked.config,
            readiness,
            streams: Drain::new(),
            listeners: Switch::new(),
            housekeeping: Switch::new(),
            lease,
            synced: node_clock,
            latest,
        }
    }

    /// Holds a connection open that never closes by itself, which is what a drain waits on.
    fn with_a_connection_that_stays_open(mut self) -> Self {
        self.listeners.run(std::future::pending());
        self
    }

    /// Drains the node, `timeout` being its `node.drain_timeout`, while the backend's time and the paused
    /// time of the runtime move together one second at a time, and answers when the node's lease was found
    /// missing from the cluster on the way.
    async fn drained(self, timeout: Duration) -> Drained {
        Box::pin(self.drain_to_the_end(timeout)).await
    }

    async fn drain_to_the_end(self, timeout: Duration) -> Drained {
        let loops = housekeeping_loops(Loops {
            backend: self.backend,
            clock: self.synced,
            latest: self.latest,
            lease: self.lease,
            config: &self.config,
            readiness: Arc::clone(&self.readiness),
            node_id: self.id,
            kind: BackendKind::Memory,
            stop: self.housekeeping.stopper(),
            metrics: Arc::new(Metrics::new(
                self.id,
                false,
                &BuildInfo {
                    version: "test",
                    protocol: "ostrel.gateway.v1",
                },
            )),
        });
        tokio::pin!(loops);
        let mut housekeeping = Housekeeping::new(self.housekeeping, loops.as_mut());
        let clock = Arc::clone(&self.clock);
        let backend = self.backend;
        let node_id = self.id;
        let started = tokio::time::Instant::now();
        let mut absent_at = Vec::new();
        let watching = async {
            loop {
                tokio::time::sleep(SECOND).await;
                clock.advance(SECOND).expect("the clock advances");
                let live = backend.nodes().await.expect("the nodes read");
                if !live.iter().any(|node| node.node_id == node_id) {
                    absent_at.push(started.elapsed());
                }
            }
        };
        let steps = tokio::select! {
            steps = drain(DrainOf {
                readiness: &self.readiness,
                streams: &self.streams,
                listeners: self.listeners,
                housekeeping: &mut housekeeping,
                lease: self.lease,
                timeout,
            }) => steps,
            () = watching => unreachable!("the watch ends with the test"),
        };
        Drained {
            steps,
            absent_at,
            took: started.elapsed(),
            readiness: self.readiness,
            streams: self.streams,
        }
    }
}

struct Drained {
    steps: Vec<DrainStep>,
    absent_at: Vec<Duration>,
    took: Duration,
    readiness: Arc<Readiness>,
    streams: Drain,
}

#[tokio::test(start_paused = true)]
async fn a_node_keeps_renewing_its_lease_while_its_connections_drain() {
    let timeout = LEASE_TTL * 3;
    let node = Node::new().await.with_a_connection_that_stays_open();

    let drained = node.drained(timeout).await;

    assert_eq!(
        drained.absent_at,
        Vec::<Duration>::new(),
        "the lease never lapsed in the {timeout:?} the drain waited for a connection that did not close"
    );
}

#[tokio::test(start_paused = true)]
async fn a_drain_takes_its_steps_in_the_order_the_cluster_needs_them() {
    let drained = Node::new().await.drained(Duration::from_secs(30)).await;

    assert_eq!(
        drained.steps,
        vec![
            DrainStep::MarkedNotReady,
            DrainStep::StoppedAcceptingConnections,
            DrainStep::MovedCallStreams,
            DrainStep::WaitedForConnections { timed_out: false },
            DrainStep::StoppedHousekeeping,
            DrainStep::LeftTheCluster { given_up: true },
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_drain_marks_the_node_not_ready_before_anything_else() {
    let drained = Node::new().await.drained(Duration::from_secs(30)).await;

    assert_eq!(
        drained.readiness.failing(Instant::now()),
        vec![ReadinessCheck::NotDraining]
    );
}

#[tokio::test(start_paused = true)]
async fn a_drain_gives_the_node_s_lease_up_so_the_cluster_does_not_wait_it_out() {
    let node = Node::new().await;
    let backend = node.backend;

    let _drained = node.drained(Duration::from_secs(30)).await;

    assert_eq!(
        backend.nodes().await.expect("the nodes read"),
        Vec::new(),
        "the node that drained is gone from the cluster"
    );
}

#[tokio::test(start_paused = true)]
async fn a_drain_waits_no_longer_than_the_drain_timeout_for_all_of_it() {
    let timeout = Duration::from_secs(30);
    let node = Node::new().await.with_a_connection_that_stays_open();

    let drained = node.drained(timeout).await;

    assert!(
        drained
            .steps
            .contains(&DrainStep::WaitedForConnections { timed_out: true }),
        "{:?} waited the drain timeout out",
        drained.steps
    );
    assert_eq!(
        drained.took, timeout,
        "connections and housekeeping together took one drain timeout, not two"
    );
}

#[tokio::test(start_paused = true)]
async fn housekeeping_that_does_not_stop_in_time_is_abandoned_and_said_so() {
    let mut node = Node::new().await;
    let mut stuck = std::pin::pin!(std::future::pending::<()>());
    let mut housekeeping = Housekeeping::new(Switch::new(), stuck.as_mut());

    let steps = drain(DrainOf {
        readiness: &node.readiness,
        streams: &node.streams,
        listeners: std::mem::take(&mut node.listeners),
        housekeeping: &mut housekeeping,
        lease: node.lease,
        timeout: Duration::from_secs(30),
    })
    .await;

    assert_eq!(
        steps,
        vec![
            DrainStep::MarkedNotReady,
            DrainStep::StoppedAcceptingConnections,
            DrainStep::MovedCallStreams,
            DrainStep::WaitedForConnections { timed_out: false },
            DrainStep::AbandonedHousekeeping,
            DrainStep::LeftTheCluster { given_up: true },
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_drain_moves_every_call_stream_the_node_still_serves() {
    let node = Node::new().await;
    let mut signal = node.streams.signal();

    let drained = node.drained(Duration::from_secs(30)).await;

    signal.drained().await;
    drop(drained.streams);
}

#[tokio::test(start_paused = true)]
async fn a_lease_that_cannot_be_given_up_is_said_so_and_does_not_keep_the_node_running() {
    let mut node = Node::new().await;
    let mut loops = std::pin::pin!(std::future::ready(()));
    let mut housekeeping = Housekeeping::new(Switch::new(), loops.as_mut());
    node.backend.faults().make_unavailable(1);

    let steps = drain(DrainOf {
        readiness: &node.readiness,
        streams: &node.streams,
        listeners: std::mem::take(&mut node.listeners),
        housekeeping: &mut housekeeping,
        lease: node.lease,
        timeout: Duration::from_secs(30),
    })
    .await;

    assert_eq!(
        steps.last(),
        Some(&DrainStep::LeftTheCluster { given_up: false }),
        "a node whose Backend refuses its leave reports that it could not give the lease up"
    );
}
