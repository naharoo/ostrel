use std::sync::Arc;
use std::time::{Duration, Instant};

use ostrel_backend::types::NodeInfo;
use ostrel_backend::{Backend as _, SystemClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_core::node_lease::NodeLease;
use ostrel_edge_grpc::gateway::drain::Drain;
use ostrel_proto::identifiers::Ts;

use super::*;
use crate::node::readiness::{Readiness, ReadinessCheck};

fn node_info() -> NodeInfo {
    NodeInfo {
        node_id: "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f"
            .parse()
            .expect("a node id"),
        version: "0.1.0".to_owned(),
        started_at: Ts::try_from(1_800_000_000_000_000).expect("an instant"),
    }
}

/// A node that is ready and holds its lease, with a task of its own on each of its two switches.
struct Draining {
    readiness: Readiness,
    streams: Drain,
    listeners: Switch,
    housekeeping: Switch,
    backend: MemoryBackend,
}

impl Draining {
    fn new() -> Self {
        let readiness = Readiness::starting();
        readiness.backend_answered(Instant::now());
        for check in ReadinessCheck::ALL {
            if check != ReadinessCheck::BackendReachable {
                readiness.satisfy(check);
            }
        }
        Self {
            readiness,
            streams: Drain::new(),
            listeners: Switch::new(),
            housekeeping: Switch::new(),
            backend: MemoryBackend::new(Arc::new(SystemClock)),
        }
    }

    /// Runs a task on each switch that ends as soon as its switch is flipped.
    fn with_obedient_tasks(mut self) -> Self {
        let listening = self.listeners.signal();
        self.listeners.run(listening);
        let housekeeping = self.housekeeping.signal();
        self.housekeeping.run(housekeeping);
        self
    }

    async fn drained(self, timeout: Duration) -> (Vec<DrainStep>, Readiness, MemoryBackend) {
        let lease = NodeLease::new(&self.backend, node_info());
        lease.renew().await.expect("the lease is taken");
        let steps = drain(DrainOf {
            readiness: &self.readiness,
            streams: &self.streams,
            listeners: self.listeners,
            housekeeping: self.housekeeping,
            lease: &lease,
            timeout,
        })
        .await;
        (steps, self.readiness, self.backend)
    }
}

#[tokio::test]
async fn a_drain_takes_its_steps_in_the_order_the_cluster_needs_them() {
    let (steps, _readiness, _backend) = Draining::new()
        .with_obedient_tasks()
        .drained(Duration::from_secs(30))
        .await;

    assert_eq!(
        steps,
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

#[tokio::test]
async fn a_drain_marks_the_node_not_ready_before_anything_else() {
    let (_steps, readiness, _backend) = Draining::new()
        .with_obedient_tasks()
        .drained(Duration::from_secs(30))
        .await;

    assert_eq!(
        readiness.failing(Instant::now()),
        vec![ReadinessCheck::NotDraining]
    );
}

#[tokio::test]
async fn a_drain_gives_the_node_s_lease_up_so_the_cluster_does_not_wait_it_out() {
    let (_steps, _readiness, backend) = Draining::new()
        .with_obedient_tasks()
        .drained(Duration::from_secs(30))
        .await;

    assert_eq!(
        backend.nodes().await.expect("the nodes read"),
        Vec::new(),
        "the node that drained is gone from the cluster"
    );
}

#[tokio::test(start_paused = true)]
async fn a_drain_waits_no_longer_than_the_drain_timeout_for_its_connections() {
    let mut node = Draining::new();
    node.listeners.run(std::future::pending());
    let timeout = Duration::from_secs(30);

    let started = tokio::time::Instant::now();
    let (steps, _readiness, _backend) = node.drained(timeout).await;

    assert!(
        steps.contains(&DrainStep::WaitedForConnections { timed_out: true }),
        "{steps:?} waited the drain timeout out"
    );
    assert!(
        started.elapsed() >= timeout,
        "it waited the whole drain timeout"
    );
}

#[tokio::test]
async fn a_drain_moves_every_call_stream_the_node_still_serves() {
    let node = Draining::new().with_obedient_tasks();
    let mut signal = node.streams.signal();

    let (_steps, _readiness, _backend) = node.drained(Duration::from_secs(30)).await;

    signal.drained().await;
}

#[tokio::test]
async fn a_lease_that_cannot_be_given_up_does_not_keep_the_node_running() {
    let node = Draining::new().with_obedient_tasks();
    let lease = NodeLease::new(&node.backend, node_info());

    let steps = drain(DrainOf {
        readiness: &node.readiness,
        streams: &node.streams,
        listeners: Switch::new(),
        housekeeping: Switch::new(),
        lease: &lease,
        timeout: Duration::from_secs(30),
    })
    .await;

    assert_eq!(
        steps.last(),
        Some(&DrainStep::LeftTheCluster { given_up: true }),
        "a node that never took a lease gives up nothing and still leaves"
    );
}
