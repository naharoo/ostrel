use ostrel_config::UserTokens;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::trace::{SpanData, SpanExporter};
use ostrel_backend::conformance::{FaultyBackend, PassOf};
use ostrel_backend::types::{ExpiryKind, NodeInfo};
use ostrel_backend::{Backend, Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_config::{BackendKind, ClusterConfig, SecretSource};
use ostrel_core::drain::Drain;
use ostrel_core::metrics::{BuildInfo, Metrics};
use ostrel_core::node_clock::NodeClock;
use ostrel_core::node_lease::{LEASE_TTL, NodeLease};
use ostrel_core::spans::{FinishedSpan, SampleRatio, SpanKind, SpanStatus};
use ostrel_core::trace_context::TraceId;
use ostrel_registry::ContractRules;
use ostrel_registry::latest_revisions::LatestRevisions;
use ostrel_values::{NodeId, Ts};

use super::*;
use crate::config_check::{CheckedConfig, Secrets};
use crate::dev::settings::DevSettings;
use crate::node::readiness::{Readiness, ReadinessCheck};
use crate::node::serving::Connections;
use crate::node::{Loops, housekeeping_loops};
use crate::telemetry::node_spans::{DRAIN_FLUSH_SLICE, NodeSpans};

const SECOND: Duration = Duration::from_secs(1);
const GRACE: Duration = Duration::from_secs(5);

/// An instant no test of the ops port's own grace reaches.
/// The end of a shutdown whose drain timeout is `timeout`, as the node computes it once when it starts to stop.
fn ends_after(timeout: Duration) -> Instant {
    Instant::now() + timeout + GRACE
}

fn streams_end<'a>(
    backend: &'a dyn Backend,
    clock: &'a NodeClock,
    node_id: NodeId,
) -> StreamsEnd<'a> {
    StreamsEnd {
        backend,
        clock: clock.local(),
        node_id,
        grace: Duration::from_secs(5),
    }
}

fn far_away() -> Instant {
    Instant::now() + Duration::from_secs(3600)
}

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
    connections: Connections,
    housekeeping: Switch,
    ready_grace: Duration,
    lease: &'static NodeLease<'static>,
    synced: &'static NodeClock,
    latest: &'static LatestRevisions,
    spans: NodeSpans,
    /// Completes when the writes of the control port the drain waits for have ended.
    writes_idle: Pin<Box<dyn Future<Output = ()>>>,
    /// Runs once the drain has answered and its housekeeping loops are still held, which is where a loop the
    /// drain gave up on would show that it goes on.
    after_the_drain: Option<Pin<Box<dyn Future<Output = ()>>>>,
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
            node_clock.local(),
            NodeInfo {
                node_id,
                version: "0.1.0".to_owned(),
                started_at: start(),
                counts: None,
                lease_ends_at: None,
            },
        )));
        lease.renew().await.expect("the lease is taken");
        let checked = CheckedConfig::of_reading(
            DevSettings::built_in().config,
            UserTokens::ReadUnverified,
            Secrets::Skip,
            &nothing(),
        )
        .expect("the dev config holds");
        let rules = Arc::new(ContractRules::new(
            checked.policy,
            checked.cel,
            checked.config.listeners.clone(),
            checked.config.quotas.clone(),
        ));
        let latest: &'static LatestRevisions =
            Box::leak(Box::new(LatestRevisions::new(Arc::clone(&rules))));
        let readiness = Arc::new(Readiness::starting(Arc::clone(&clock) as Arc<dyn Clock>));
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
            connections: Connections::new(),
            housekeeping: Switch::new(),
            ready_grace: Duration::ZERO,
            lease,
            synced: node_clock,
            latest,
            spans: no_spans(),
            writes_idle: Box::pin(std::future::ready(())),
            after_the_drain: None,
        }
    }

    /// A node that runs `check` after its drain has answered, with its housekeeping loops not yet dropped.
    fn checked_after_the_drain(mut self, check: impl Future<Output = ()> + 'static) -> Self {
        self.after_the_drain = Some(Box::pin(check));
        self
    }

    /// A node whose `node.ready_grace` is `grace`.
    fn accepting_for(mut self, grace: Duration) -> Self {
        self.ready_grace = grace;
        self
    }

    /// A node whose control port still runs a write that ends when `writes_idle` completes.
    fn with_writes_until(mut self, writes_idle: impl Future<Output = ()> + 'static) -> Self {
        self.writes_idle = Box::pin(writes_idle);
        self
    }

    /// A node that exports its spans through `exporter`.
    fn exporting_through(mut self, exporter: impl SpanExporter + 'static) -> Self {
        self.spans = NodeSpans::exporting(exporter, self.id, SampleRatio::NEVER);
        self
    }

    /// Holds a connection open that never closes by itself, which is what a drain waits on.
    fn with_a_connection_that_stays_open(mut self) -> Self {
        self.listeners.run("a connection", std::future::pending());
        self
    }

    /// Holds a connection open for `lasting`, which is how long a drain waits for it.
    fn with_a_connection_that_closes_after(mut self, lasting: Duration) -> Self {
        self.listeners.run("a connection", async move {
            tokio::time::sleep(lasting).await;
        });
        self
    }

    /// Drains the node, `timeout` being its `node.drain_timeout`, while the backend's time and the paused
    /// time of the runtime move together one second at a time, and answers when the node's lease was found
    /// missing from the cluster on the way.
    async fn drained(self, timeout: Duration) -> Drained {
        Box::pin(self.drain_to_the_end(timeout)).await
    }

    async fn drain_to_the_end(self, timeout: Duration) -> Drained {
        let metrics = Arc::new(Metrics::new(
            self.id,
            false,
            &BuildInfo {
                version: "test",
                protocol: "ostrel.gateway.v1",
            },
        ));
        let cluster_sampler = ostrel_core::cluster_sampler::ClusterSampler::new(
            self.backend,
            self.synced.local(),
            self.id,
            &metrics,
        );
        let loops = housekeeping_loops(Loops {
            shards: None,
            kinds_report: Arc::new(crate::node::kind_tasks::KindsReport::new(Arc::clone(
                &metrics,
            ))),
            backend: self.backend,
            clock: self.synced,
            latest: self.latest,
            lease: self.lease,
            config: &self.config,
            readiness: Arc::clone(&self.readiness),
            node_id: self.id,
            kind: BackendKind::Memory,
            stop: self.housekeeping.stopper(),
            metrics: Arc::clone(&metrics),
            cluster_sampler: &cluster_sampler,
            retry_queue: ostrel_core::dispatch::retry_timers::retry_timers().1,
            retry_timers: ostrel_core::dispatch::retry_timers::RetryTimers::disconnected(),
            draws: crate::node::draws::Draws::RANDOM,
            stops: ostrel_core::stop_notices::StopNotices::new(),
        });
        tokio::pin!(loops);
        let mut housekeeping = Housekeeping::new(self.housekeeping, loops.as_mut());
        let clock = Arc::clone(&self.clock);
        let backend = self.backend;
        let node_id = self.id;
        let started = Instant::now();
        let accepting = self.listeners.stopper();
        let stopped_accepting = tokio::spawn(async move {
            accepting.signal().await;
            started.elapsed()
        });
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
                connections: &self.connections,
                housekeeping: &mut housekeeping,
                lease: self.lease,
                streams_end: streams_end(self.backend, self.synced, self.id),
                spans: &self.spans,
                writes_idle: self.writes_idle,
                ready_grace: self.ready_grace,
                timeout,
                ends_by: ends_after(timeout),
            }) => steps,
            () = watching => unreachable!("the watch ends with the test"),
        };
        if let Some(check) = self.after_the_drain {
            check.await;
        }
        Drained {
            stopped_accepting_after: stopped_accepting.await.expect("the observer ran"),
            steps,
            absent_at,
            took: started.elapsed(),
            readiness: self.readiness,
            streams: self.streams,
        }
    }
}

struct Drained {
    /// How long after the drain began its Listeners were told to stop accepting.
    stopped_accepting_after: Duration,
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
            DrainStep::FlushedSpans { timed_out: false },
            DrainStep::LeftTheCluster { given_up: true },
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_drain_marks_the_node_not_ready_before_anything_else() {
    let drained = Node::new().await.drained(Duration::from_secs(30)).await;

    assert_eq!(
        drained.readiness.failing(),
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
        connections: &node.connections,
        housekeeping: &mut housekeeping,
        lease: node.lease,
        streams_end: streams_end(node.backend, node.synced, node.id),
        spans: &node.spans,
        writes_idle: std::future::ready(()),
        ready_grace: Duration::ZERO,
        timeout: Duration::from_secs(30),
        ends_by: ends_after(Duration::from_secs(30)),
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
            DrainStep::FlushedSpans { timed_out: false },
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
        connections: &node.connections,
        housekeeping: &mut housekeeping,
        lease: node.lease,
        streams_end: streams_end(node.backend, node.synced, node.id),
        spans: &node.spans,
        writes_idle: std::future::ready(()),
        ready_grace: Duration::ZERO,
        timeout: Duration::from_secs(30),
        ends_by: ends_after(Duration::from_secs(30)),
    })
    .await;

    assert_eq!(
        steps.last(),
        Some(&DrainStep::LeftTheCluster { given_up: false }),
        "a node whose Backend refuses its leave reports that it could not give the lease up"
    );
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
    fn lines(&self) -> Vec<String> {
        let bytes = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        String::from_utf8_lossy(&bytes)
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

fn logging() -> (Logs, tracing::subscriber::DefaultGuard) {
    let logs = Logs::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(logs.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    (logs, crate::test_support::set_logger(subscriber))
}

#[tokio::test]
async fn a_task_of_a_switch_that_ends_while_the_node_serves_is_logged_as_an_error_with_its_name() {
    let (logs, _guard) = logging();
    let mut switch = Switch::new();

    switch.run("the wake loop", async {});
    assert!(!switch.joined(Duration::MAX).await);

    let lines = logs.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("ERROR"), "{}", lines[0]);
    assert!(
        lines[0].contains("a task of this node ended while the node serves"),
        "{}",
        lines[0]
    );
    assert!(lines[0].contains("task=\"the wake loop\""), "{}", lines[0]);
}

#[tokio::test]
async fn a_task_of_a_switch_that_panics_is_logged_as_an_error_with_its_name() {
    let (logs, _guard) = logging();
    let mut switch = Switch::new();

    switch.run("the stop notice follower", async {
        panic!("a stop notice that cannot be read");
    });
    assert!(!switch.joined(Duration::MAX).await);

    let lines: Vec<String> = logs
        .lines()
        .into_iter()
        .filter(|line| line.contains("ERROR"))
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("a task of this node panicked"),
        "{}",
        lines[0]
    );
    assert!(
        lines[0].contains("task=\"the stop notice follower\""),
        "{}",
        lines[0]
    );
}

#[tokio::test]
async fn a_task_that_ends_because_its_switch_was_flipped_is_not_logged() {
    let (logs, _guard) = logging();
    let mut switch = Switch::new();
    let stop = switch.signal();
    switch.run("the wake loop", stop);

    switch.flip();
    assert!(!switch.joined(Duration::MAX).await);

    assert_eq!(logs.lines(), Vec::<String>::new());
}

#[tokio::test]
async fn a_task_a_switch_abandons_is_stopped_with_it() {
    struct Dropped(Option<tokio::sync::oneshot::Sender<()>>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            if let Some(sender) = self.0.take() {
                let _sent = sender.send(());
            }
        }
    }
    let (dropped, was_dropped) = tokio::sync::oneshot::channel();
    let mut switch = Switch::new();
    let guard = Dropped(Some(dropped));
    switch.run("a task that never ends", async move {
        let _held = guard;
        std::future::pending::<()>().await;
    });
    tokio::task::yield_now().await;

    drop(switch);

    assert_eq!(was_dropped.await, Ok(()));
}

/// A node whose every check holds, its Backend having just answered on the clock it is judged on.
fn a_ready_node() -> Arc<Readiness> {
    let readiness = Arc::new(Readiness::starting(Arc::new(ManualClock::new(start()))));
    for check in ReadinessCheck::ALL {
        readiness.satisfy(check);
    }
    readiness.backend_answered();
    readiness
}

#[tokio::test]
async fn a_task_that_ends_while_the_node_serves_makes_the_node_not_ready() {
    let readiness = a_ready_node();
    let mut switch = Switch::watched_by(Arc::clone(&readiness));

    switch.run("the wake loop", async {});
    assert!(!switch.joined(Duration::MAX).await);

    assert_eq!(readiness.failing(), [ReadinessCheck::TasksRunning]);
}

#[tokio::test]
async fn a_task_that_panics_makes_the_node_not_ready() {
    let readiness = a_ready_node();
    let mut switch = Switch::watched_by(Arc::clone(&readiness));

    switch.run("the stop notice follower", async {
        panic!("a stop notice that cannot be read");
    });
    assert!(!switch.joined(Duration::MAX).await);

    assert_eq!(readiness.failing(), [ReadinessCheck::TasksRunning]);
}

#[tokio::test]
async fn a_task_that_ends_because_its_switch_was_flipped_leaves_the_node_ready() {
    let readiness = a_ready_node();
    let mut switch = Switch::watched_by(Arc::clone(&readiness));
    let stop = switch.signal();
    switch.run("the wake loop", stop);

    switch.flip();
    assert!(!switch.joined(Duration::MAX).await);

    assert_eq!(readiness.failing(), []);
}

#[tokio::test]
async fn tasks_that_are_still_running_leave_the_node_ready() {
    let readiness = a_ready_node();
    let mut switch = Switch::watched_by(Arc::clone(&readiness));
    let stop = switch.signal();
    switch.run("the wake loop", stop);
    tokio::task::yield_now().await;

    assert_eq!(readiness.failing(), []);
    switch.flip();
    assert!(!switch.joined(Duration::MAX).await);
}

#[tokio::test(start_paused = true)]
async fn a_drain_says_once_that_it_gave_the_lease_up() {
    let (logs, _logger) = logging();
    let node = Node::new().await;

    let _drained = node.drained(Duration::from_secs(30)).await;

    let said: Vec<String> = logs
        .lines()
        .into_iter()
        .filter(|line| line.contains("this node gave its lease up"))
        .collect();
    assert_eq!(said.len(), 1, "{said:?}");
}

#[tokio::test(start_paused = true)]
async fn a_drain_whose_lease_cannot_be_given_up_says_so_once_and_never_that_it_was() {
    let (logs, _logger) = logging();
    let mut node = Node::new().await;
    let mut loops = std::pin::pin!(std::future::ready(()));
    let mut housekeeping = Housekeeping::new(Switch::new(), loops.as_mut());
    node.backend.faults().make_unavailable(1);

    let _steps = drain(DrainOf {
        readiness: &node.readiness,
        streams: &node.streams,
        listeners: std::mem::take(&mut node.listeners),
        connections: &node.connections,
        housekeeping: &mut housekeeping,
        lease: node.lease,
        streams_end: streams_end(node.backend, node.synced, node.id),
        spans: &node.spans,
        writes_idle: std::future::ready(()),
        ready_grace: Duration::ZERO,
        timeout: Duration::from_secs(30),
        ends_by: ends_after(Duration::from_secs(30)),
    })
    .await;

    let lines = logs.lines();
    let count = |text: &str| lines.iter().filter(|line| line.contains(text)).count();
    assert_eq!(
        count("this node could not give its lease up"),
        1,
        "{lines:?}"
    );
    assert_eq!(count("this node gave its lease up"), 0, "{lines:?}");
}

/// How a connection answers the node's request that it close.
#[derive(Clone, Copy)]
enum Peer {
    AnswersShutdownPing,
    IgnoresShutdownPing,
}

/// A connection as a serving task holds it: its own task, which the node does not own and which ends only when
/// the connection does, and the end of the socket the client holds.
fn a_connection(
    switch: &mut Switch,
    connections: &Connections,
    peer: Peer,
) -> tokio::io::DuplexStream {
    use tokio::io::AsyncReadExt as _;
    let (server_end, client_end) = tokio::io::duplex(64);
    let mut server_end = connections.track(server_end);
    let shutdown_asked = switch.signal();
    switch.run("a connection", async move {
        let connection = tokio::spawn(async move {
            let mut byte = [0_u8; 1];
            match peer {
                Peer::AnswersShutdownPing => tokio::select! {
                    () = shutdown_asked => {}
                    _read = server_end.read(&mut byte) => {}
                },
                Peer::IgnoresShutdownPing => {
                    let _read = server_end.read(&mut byte).await;
                }
            }
        });
        let _ended = connection.await;
    });
    client_end
}

/// Reads what the client end of a connection sees once the node is done with it: the end of the stream.
async fn closed_by_the_node(mut client_end: tokio::io::DuplexStream) -> usize {
    use tokio::io::AsyncReadExt as _;
    let mut byte = [0_u8; 1];
    tokio::time::timeout(Duration::from_secs(3600), client_end.read(&mut byte))
        .await
        .expect("the node closed the connection")
        .expect("the connection ends cleanly")
}

fn cut_lines(logs: &Logs) -> Vec<String> {
    logs.lines()
        .into_iter()
        .filter(|line| line.contains("cut="))
        .collect()
}

#[tokio::test(start_paused = true)]
async fn connections_that_answer_the_shutdown_ping_end_before_the_drain_timeout_and_none_is_cut() {
    let (logs, _logger) = logging();
    let mut node = Node::new().await;
    let client = a_connection(
        &mut node.listeners,
        &node.connections,
        Peer::AnswersShutdownPing,
    );

    let drained = node.drained(Duration::from_secs(30)).await;

    assert!(
        drained
            .steps
            .contains(&DrainStep::WaitedForConnections { timed_out: false }),
        "{:?}",
        drained.steps
    );
    assert_eq!(cut_lines(&logs), Vec::<String>::new());
    assert_eq!(closed_by_the_node(client).await, 0);
}

#[tokio::test(start_paused = true)]
async fn connections_that_ignore_the_shutdown_ping_are_cut_when_the_drain_timeout_runs_out_and_the_node_says_how_many()
 {
    let (logs, _logger) = logging();
    let timeout = Duration::from_secs(30);
    let mut node = Node::new().await;
    let first = a_connection(
        &mut node.listeners,
        &node.connections,
        Peer::IgnoresShutdownPing,
    );
    let second = a_connection(
        &mut node.listeners,
        &node.connections,
        Peer::IgnoresShutdownPing,
    );

    let drained = node.drained(timeout).await;

    assert_eq!(
        drained.took, timeout,
        "the cut is at the drain timeout, not after it"
    );
    assert!(
        drained
            .steps
            .contains(&DrainStep::WaitedForConnections { timed_out: true }),
        "{:?}",
        drained.steps
    );
    let cut = cut_lines(&logs);
    assert_eq!(cut.len(), 1, "{cut:?}");
    assert!(cut[0].contains("WARN"), "{}", cut[0]);
    assert!(
        cut[0].contains("this node cut the connections still open when the drain timeout ran out"),
        "{}",
        cut[0]
    );
    assert!(cut[0].contains("cut=2"), "{}", cut[0]);
    assert_eq!(closed_by_the_node(first).await, 0);
    assert_eq!(closed_by_the_node(second).await, 0);
}

#[tokio::test(start_paused = true)]
async fn only_the_connections_still_open_at_the_drain_timeout_are_cut_and_counted() {
    let (logs, _logger) = logging();
    let mut node = Node::new().await;
    let honouring = a_connection(
        &mut node.listeners,
        &node.connections,
        Peer::AnswersShutdownPing,
    );
    let ignoring = a_connection(
        &mut node.listeners,
        &node.connections,
        Peer::IgnoresShutdownPing,
    );

    let _drained = node.drained(Duration::from_secs(30)).await;

    let cut = cut_lines(&logs);
    assert_eq!(cut.len(), 1, "{cut:?}");
    assert!(cut[0].contains("cut=1"), "{}", cut[0]);
    assert_eq!(closed_by_the_node(honouring).await, 0);
    assert_eq!(closed_by_the_node(ignoring).await, 0);
}

#[tokio::test(start_paused = true)]
async fn a_drain_that_cut_connections_still_gives_the_lease_up() {
    let mut node = Node::new().await;
    let _client = a_connection(
        &mut node.listeners,
        &node.connections,
        Peer::IgnoresShutdownPing,
    );
    let backend = node.backend;

    let drained = node.drained(Duration::from_secs(30)).await;

    assert_eq!(
        drained.steps.last(),
        Some(&DrainStep::LeftTheCluster { given_up: true })
    );
    assert_eq!(backend.nodes().await.expect("the nodes read"), Vec::new());
}

#[tokio::test(start_paused = true)]
async fn an_ops_port_whose_connections_answer_the_shutdown_ping_ends_at_once_and_nothing_is_cut() {
    let (logs, _logger) = logging();
    let connections = Connections::new();
    let mut ops = Switch::new();
    let client = a_connection(&mut ops, &connections, Peer::AnswersShutdownPing);
    let started = Instant::now();

    ops.stopped_within(GRACE, far_away(), &connections).await;

    assert_eq!(started.elapsed(), Duration::ZERO);
    assert_eq!(cut_lines(&logs), Vec::<String>::new());
    assert_eq!(closed_by_the_node(client).await, 0);
}

#[tokio::test(start_paused = true)]
async fn an_ops_port_whose_connection_ignores_the_shutdown_ping_is_cut_at_the_shutdown_grace_and_the_node_says_so()
 {
    let (logs, _logger) = logging();
    let connections = Connections::new();
    let mut ops = Switch::new();
    let client = a_connection(&mut ops, &connections, Peer::IgnoresShutdownPing);
    let grace = Duration::from_secs(5);
    let started = Instant::now();

    ops.stopped_within(grace, far_away(), &connections).await;

    assert_eq!(started.elapsed(), grace);
    let cut = cut_lines(&logs);
    assert_eq!(cut.len(), 1, "{cut:?}");
    assert!(cut[0].contains("WARN"), "{}", cut[0]);
    assert!(
        cut[0].contains("this node cut the connections still open when the shutdown grace ran out"),
        "{}",
        cut[0]
    );
    assert!(cut[0].contains("cut=1"), "{}", cut[0]);
    assert_eq!(closed_by_the_node(client).await, 0);
}

#[tokio::test(start_paused = true)]
async fn an_ops_port_with_no_connection_ends_at_once_and_says_nothing() {
    let (logs, _logger) = logging();
    let connections = Connections::new();
    let ops = Switch::new();
    let started = Instant::now();

    ops.stopped_within(GRACE, far_away(), &connections).await;

    assert_eq!(started.elapsed(), Duration::ZERO);
    assert_eq!(cut_lines(&logs), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn a_drain_that_ran_out_on_a_task_that_holds_no_connection_cuts_nothing_and_says_nothing() {
    let (logs, _logger) = logging();
    let node = Node::new().await.with_a_connection_that_stays_open();

    let drained = node.drained(Duration::from_secs(30)).await;

    assert!(
        drained
            .steps
            .contains(&DrainStep::WaitedForConnections { timed_out: true }),
        "{:?}",
        drained.steps
    );
    assert_eq!(cut_lines(&logs), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn an_ops_port_that_ran_out_on_a_task_that_holds_no_connection_cuts_nothing_and_says_nothing()
{
    let (logs, _logger) = logging();
    let connections = Connections::new();
    let mut ops = Switch::new();
    ops.run("a task that never ends", std::future::pending());
    let grace = Duration::from_secs(5);
    let started = Instant::now();

    ops.stopped_within(grace, far_away(), &connections).await;

    assert_eq!(started.elapsed(), grace);
    assert_eq!(cut_lines(&logs), Vec::<String>::new());
}

/// A node whose housekeeping is `loops`, drained with `node.drain_timeout` of 30 s and `node.shutdown_grace` of
/// 5 s: the steps it took, how long it took on the paused clock, and what it logged.
async fn drained_with<L: Future<Output = ()>>(
    node: &mut Node,
    housekeeping: &mut Housekeeping<'_, L>,
) -> (Vec<DrainStep>, Duration) {
    let started = Instant::now();
    let steps = tokio::time::timeout(
        Duration::from_secs(40),
        drain(DrainOf {
            readiness: &node.readiness,
            streams: &node.streams,
            listeners: std::mem::take(&mut node.listeners),
            connections: &node.connections,
            housekeeping,
            lease: node.lease,
            streams_end: streams_end(node.backend, node.synced, node.id),
            spans: &node.spans,
            writes_idle: std::future::ready(()),
            ready_grace: Duration::ZERO,
            timeout: Duration::from_secs(30),
            ends_by: ends_after(Duration::from_secs(30)),
        }),
    )
    .await
    .expect("the drain ended before 40 s, ten past the end of the shutdown");
    (steps, started.elapsed())
}

#[tokio::test(start_paused = true)]
async fn a_lease_give_up_the_backend_does_not_answer_by_the_end_of_the_shutdown_is_abandoned_and_said_so()
 {
    let (logs, _logger) = logging();
    let mut node = Node::new().await;
    let mut loops = std::pin::pin!(std::future::ready(()));
    let mut housekeeping = Housekeeping::new(Switch::new(), loops.as_mut());
    let held = node.backend.faults().hold_calls();

    let (steps, took) = drained_with(&mut node, &mut housekeeping).await;

    assert_eq!(
        held.calls(),
        1,
        "the leave reached the Backend and was held"
    );
    assert_eq!(
        steps.last(),
        Some(&DrainStep::LeftTheCluster { given_up: false })
    );
    assert_eq!(
        took,
        Duration::from_secs(35),
        "the drain timeout plus the shutdown grace"
    );
    let lines = logs.lines();
    let count = |text: &str| lines.iter().filter(|line| line.contains(text)).count();
    assert_eq!(
        count("this node did not give its lease up in time"),
        1,
        "{lines:?}"
    );
    assert_eq!(count("this node gave its lease up"), 0, "{lines:?}");
}

#[tokio::test(start_paused = true)]
async fn housekeeping_that_does_not_stop_is_abandoned_at_the_end_of_the_shutdown_not_the_drain_timeout()
 {
    let mut node = Node::new().await;
    let mut stuck = std::pin::pin!(std::future::pending::<()>());
    let mut housekeeping = Housekeeping::new(Switch::new(), stuck.as_mut());

    let (steps, took) = drained_with(&mut node, &mut housekeeping).await;

    assert!(
        steps.contains(&DrainStep::AbandonedHousekeeping),
        "{steps:?}"
    );
    assert_eq!(took, Duration::from_secs(35));
}

#[tokio::test(start_paused = true)]
async fn housekeeping_that_stops_between_the_drain_timeout_and_the_end_of_the_shutdown_is_waited_for()
 {
    let mut node = Node::new().await.with_a_connection_that_stays_open();
    let switch = Switch::new();
    let stop = switch.stopper().signal();
    let mut loops = std::pin::pin!(async move {
        stop.await;
        tokio::time::sleep(Duration::from_secs(3)).await;
    });
    let mut housekeeping = Housekeeping::new(switch, loops.as_mut());

    let (steps, took) = drained_with(&mut node, &mut housekeeping).await;

    assert!(steps.contains(&DrainStep::StoppedHousekeeping), "{steps:?}");
    assert_eq!(took, Duration::from_secs(33));
}

#[tokio::test(start_paused = true)]
async fn an_ops_port_is_cut_no_later_than_the_end_of_the_shutdown_even_when_its_own_grace_is_longer()
 {
    let connections = Connections::new();
    let mut ops = Switch::new();
    let client = a_connection(&mut ops, &connections, Peer::IgnoresShutdownPing);
    let started = Instant::now();

    ops.stopped_within(
        Duration::from_secs(5),
        started + Duration::from_secs(2),
        &connections,
    )
    .await;

    assert_eq!(started.elapsed(), Duration::from_secs(2));
    assert_eq!(closed_by_the_node(client).await, 0);
}

#[tokio::test(start_paused = true)]
async fn an_ops_port_stopped_after_the_end_of_the_shutdown_is_cut_at_once() {
    let connections = Connections::new();
    let mut ops = Switch::new();
    let client = a_connection(&mut ops, &connections, Peer::IgnoresShutdownPing);
    let started = Instant::now();

    ops.stopped_within(GRACE, started, &connections).await;

    assert_eq!(started.elapsed(), Duration::ZERO);
    assert_eq!(closed_by_the_node(client).await, 0);
}

/// A connection of a serving task that ignores the shutdown ping. When the cut ends its read, the serving task ends
/// at once, as the task that accepted it does, and a handler the cut interrupted goes on for `lingers` before
/// the connection is dropped: `lingered` answers whether `node` still held its lease when it was dropped, and
/// is never answered by a connection that is never dropped.
fn a_connection_whose_handler_outlives_the_cut(
    node: &mut Node,
    lingers: Option<Duration>,
) -> tokio::sync::oneshot::Receiver<bool> {
    use tokio::io::AsyncReadExt as _;
    let (lingered, was_lingering) = tokio::sync::oneshot::channel();
    let (read_ended, serving_ends) = tokio::sync::oneshot::channel::<()>();
    let (server_end, client_end) = tokio::io::duplex(64);
    let mut server_end = node.connections.track(server_end);
    let (backend, id) = (node.backend, node.id);
    drop(tokio::spawn(async move {
        let _client_end = client_end;
        let mut byte = [0_u8; 1];
        let _read = server_end.read(&mut byte).await;
        let _told = read_ended.send(());
        let Some(lingers) = lingers else {
            return std::future::pending::<()>().await;
        };
        tokio::time::sleep(lingers).await;
        let holding = backend
            .nodes()
            .await
            .is_ok_and(|nodes| nodes.iter().any(|node| node.node_id == id));
        drop(server_end);
        let _told = lingered.send(holding);
    }));
    node.listeners.run("a connection", async move {
        let _ended = serving_ends.await;
    });
    was_lingering
}

#[tokio::test(start_paused = true)]
async fn the_lease_is_given_up_only_after_the_connections_the_cut_ended_have_closed() {
    let mut node = Node::new().await;
    let lingering = a_connection_whose_handler_outlives_the_cut(&mut node, Some(3 * SECOND));

    let drained = node.drained(Duration::from_secs(30)).await;

    assert_eq!(
        lingering.await,
        Ok(true),
        "the connection closed while the node still held its lease"
    );
    assert_eq!(drained.took, Duration::from_secs(33));
    assert_eq!(
        drained.steps.last(),
        Some(&DrainStep::LeftTheCluster { given_up: true })
    );
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_never_closes_after_the_cut_is_given_up_on_at_the_end_of_the_shutdown_and_said_so()
 {
    let (logs, _logger) = logging();
    let mut node = Node::new().await;
    let _never_dropped = a_connection_whose_handler_outlives_the_cut(&mut node, None);

    let drained = node.drained(Duration::from_secs(30)).await;

    assert_eq!(drained.took, Duration::from_secs(35));
    assert_eq!(
        drained.steps.last(),
        Some(&DrainStep::LeftTheCluster { given_up: true })
    );
    let lines = logs.lines();
    let said: Vec<&String> = lines
        .iter()
        .filter(|line| {
            line.contains("connections of this node were still open when its shutdown ended")
        })
        .collect();
    assert_eq!(said.len(), 1, "{lines:?}");
    assert!(said[0].contains("open=1"), "{}", said[0]);
}

fn no_spans() -> NodeSpans {
    NodeSpans::none()
}

/// An exporter that keeps every span it is handed, or never answers.
#[derive(Debug, Clone, Default)]
struct Kept {
    names: Arc<std::sync::Mutex<Vec<String>>>,
    silent: bool,
}

impl SpanExporter for Kept {
    async fn export(&self, batch: Vec<SpanData>) -> OTelSdkResult {
        if self.silent {
            std::future::pending::<()>().await;
        }
        self.names
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend(batch.iter().map(|span| span.name.to_string()));
        Ok(())
    }
}

fn sampled(name: &str) -> FinishedSpan {
    FinishedSpan {
        trace_id: TraceId::from_traceparent(
            "00-0af7651916cd43dd8448eb211c80319c-00f067aa0ba902b7-01",
        )
        .unwrap(),
        span_id: ostrel_backend::types::SpanId::try_from([0, 0, 0, 0, 0, 0, 0, 2]).unwrap(),
        parent_span_id: None,
        trace_flags: 1,
        trace_state: String::new(),
        name: name.to_owned(),
        kind: SpanKind::Internal,
        start: Ts::try_from(1).unwrap(),
        end: Ts::try_from(2).unwrap(),
        attributes: Vec::new(),
        events: Vec::new(),
        links: Vec::new(),
        status: SpanStatus::Unset,
    }
}

#[tokio::test(start_paused = true)]
async fn a_drain_exports_the_spans_still_queued_before_the_node_leaves() {
    let exporter = Kept::default();
    let node = Node::new().await.exporting_through(exporter.clone());
    node.spans
        .sink()
        .finished(sampled("ostrel.call acme/Create"));

    let drained = node.drained(Duration::from_secs(30)).await;

    assert_eq!(
        drained.steps,
        vec![
            DrainStep::MarkedNotReady,
            DrainStep::StoppedAcceptingConnections,
            DrainStep::MovedCallStreams,
            DrainStep::WaitedForConnections { timed_out: false },
            DrainStep::StoppedHousekeeping,
            DrainStep::FlushedSpans { timed_out: false },
            DrainStep::LeftTheCluster { given_up: true },
        ]
    );
    assert_eq!(
        *exporter.names.lock().unwrap(),
        vec!["ostrel.call acme/Create".to_owned()]
    );
}

#[tokio::test(start_paused = true)]
async fn a_collector_that_never_answers_holds_the_drain_for_the_flush_slice_and_no_longer() {
    let exporter = Kept {
        silent: true,
        ..Kept::default()
    };
    let node = Node::new().await.exporting_through(exporter);
    node.spans.sink().finished(sampled("never answered"));

    let drained = node.drained(Duration::from_secs(30)).await;

    assert!(
        drained
            .steps
            .contains(&DrainStep::FlushedSpans { timed_out: true }),
        "{:?}",
        drained.steps
    );
    assert_eq!(drained.took, DRAIN_FLUSH_SLICE);
    assert_eq!(
        drained.steps.last(),
        Some(&DrainStep::LeftTheCluster { given_up: true }),
        "the lease is given up while the flush waits, not after it"
    );
}

#[tokio::test(start_paused = true)]
async fn a_write_that_ends_a_call_while_the_node_drains_has_its_span_exported_before_the_flush() {
    let exporter = Kept::default();
    let node = Node::new().await.exporting_through(exporter.clone());
    let sink = node.spans.sink();
    let (ended, gate) = tokio::sync::oneshot::channel::<()>();
    let node = node.with_writes_until(async move {
        let _opened = gate.await;
        sink.finished(sampled("ostrel.call acme/Cancelled"));
    });

    let (drained, ()) = tokio::join!(node.drained(Duration::from_secs(30)), async {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let _sent = ended.send(());
    });

    assert!(
        drained
            .steps
            .contains(&DrainStep::FlushedSpans { timed_out: false }),
        "{:?}",
        drained.steps
    );
    assert_eq!(
        *exporter.names.lock().unwrap(),
        vec!["ostrel.call acme/Cancelled".to_owned()]
    );
    assert_eq!(drained.took, Duration::from_secs(3));
}

#[tokio::test(start_paused = true)]
async fn a_write_that_never_ends_holds_the_flush_for_half_the_time_left_and_the_spans_queued_are_still_exported()
 {
    let (logs, _logger) = logging();
    let exporter = Kept::default();
    let node = Node::new()
        .await
        .exporting_through(exporter.clone())
        .with_writes_until(std::future::pending());
    node.spans
        .sink()
        .finished(sampled("ostrel.call acme/Create"));

    let drained = node.drained(Duration::from_secs(30)).await;

    assert_eq!(drained.took, (Duration::from_secs(30) + GRACE) / 2);
    assert_eq!(
        *exporter.names.lock().unwrap(),
        vec!["ostrel.call acme/Create".to_owned()]
    );
    assert_eq!(
        drained.steps.last(),
        Some(&DrainStep::LeftTheCluster { given_up: true })
    );
    let lines = logs.lines();
    let said = lines
        .iter()
        .filter(|line| line.contains("a write of the control port was still running"))
        .count();
    assert_eq!(said, 1);
}

#[tokio::test(start_paused = true)]
async fn the_lease_is_given_up_while_the_flush_waits_for_a_collector_that_never_answers() {
    let exporter = Kept {
        silent: true,
        ..Kept::default()
    };
    let node = Node::new().await.exporting_through(exporter);
    let sink = node.spans.sink();
    let (ended, gate) = tokio::sync::oneshot::channel::<()>();
    let node = node.with_writes_until(async move {
        let _opened = gate.await;
        sink.finished(sampled("never answered"));
    });
    let write_ends_at = Duration::from_secs(3);

    let (drained, ()) = tokio::join!(node.drained(Duration::from_secs(30)), async {
        tokio::time::sleep(write_ends_at).await;
        let _sent = ended.send(());
    });

    assert_eq!(drained.took, write_ends_at + DRAIN_FLUSH_SLICE);
    assert!(
        drained
            .steps
            .contains(&DrainStep::FlushedSpans { timed_out: true }),
        "{:?}",
        drained.steps
    );
    let left_at = drained
        .absent_at
        .first()
        .copied()
        .expect("the lease was given up");
    assert!(
        left_at <= write_ends_at + SECOND,
        "the lease was found missing at {left_at:?}, after the flush had run for its slice"
    );
}

#[tokio::test(start_paused = true)]
async fn the_warning_about_the_spans_a_flush_lost_gives_their_number() {
    let (logs, _logger) = logging();
    let exporter = Kept {
        silent: true,
        ..Kept::default()
    };
    let node = Node::new().await.exporting_through(exporter);
    for name in ["one", "two", "three"] {
        node.spans.sink().finished(sampled(name));
    }

    let drained = node.drained(Duration::from_secs(30)).await;

    assert!(
        drained
            .steps
            .contains(&DrainStep::FlushedSpans { timed_out: true })
    );
    let lines = logs.lines();
    let said: Vec<&String> = lines
        .iter()
        .filter(|line| line.contains("were not exported before its flush ended"))
        .collect();
    assert_eq!(said.len(), 1, "{lines:?}");
    assert!(said[0].contains("lost=3"), "{}", said[0]);
}

#[tokio::test(start_paused = true)]
async fn a_reaper_pass_in_flight_when_housekeeping_is_told_to_stop_is_waited_for_until_it_ends() {
    let node = Node::new()
        .await
        .with_a_connection_that_closes_after(Duration::from_secs(10));
    let hold = node
        .backend
        .faults()
        .hold_pass_of(PassOf::Reaper(ExpiryKind::Queue));
    let housekeeping_told_to_stop = node.housekeeping.stopper();
    let backend = node.backend;
    let node_id = node.id;
    let releasing = tokio::spawn({
        let hold = Arc::clone(&hold);
        async move {
            hold.until_calls(1).await;
            housekeeping_told_to_stop.signal().await;
            let live = backend.nodes().await.expect("the nodes read");
            hold.release();
            live.iter().any(|node| node.node_id == node_id)
        }
    });

    let drained = node.drained(Duration::from_secs(30)).await;

    let lease_held_at_release = releasing.await.expect("the hold was released");
    assert_eq!(
        hold.calls(),
        1,
        "one pass was in flight when the drain began to stop it"
    );
    assert!(
        lease_held_at_release,
        "the drain waited for the pass in flight: the node was still in the cluster when the pass was released"
    );
    assert_eq!(
        drained.steps,
        vec![
            DrainStep::MarkedNotReady,
            DrainStep::StoppedAcceptingConnections,
            DrainStep::MovedCallStreams,
            DrainStep::WaitedForConnections { timed_out: false },
            DrainStep::StoppedHousekeeping,
            DrainStep::FlushedSpans { timed_out: false },
            DrainStep::LeftTheCluster { given_up: true },
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_reaper_pass_that_outlasts_the_drain_timeout_makes_no_backend_call_once_the_drain_has_ended()
 {
    let node = Node::new()
        .await
        .with_a_connection_that_closes_after(Duration::from_secs(10));
    let backend = node.backend;
    let pass = backend
        .faults()
        .hold_pass_of(PassOf::Reaper(ExpiryKind::Queue));
    let calls_after_release = Arc::new(AtomicUsize::new(usize::MAX));
    let node = node.checked_after_the_drain({
        let pass = Arc::clone(&pass);
        let calls_after_release = Arc::clone(&calls_after_release);
        async move {
            let calls = backend.faults().hold_calls();
            pass.release();
            tokio::time::timeout(Duration::from_secs(30), async {
                tokio::select! {
                    () = pass.until_abandoned(1) => {}
                    () = calls.until_calls(1) => {}
                }
            })
            .await
            .expect(
                "the pass in flight was either aborted at its hold or made a call once released",
            );
            calls_after_release.store(calls.calls(), Ordering::SeqCst);
            calls.release();
        }
    });

    let drained = node.drained(Duration::from_secs(30)).await;

    assert!(
        drained.steps.contains(&DrainStep::AbandonedHousekeeping),
        "{:?}",
        drained.steps
    );
    assert_eq!(
        pass.calls(),
        1,
        "the pass was in flight when it was abandoned"
    );
    assert_eq!(
        calls_after_release.load(Ordering::SeqCst),
        0,
        "the abandoned pass went on to call the Backend after the drain had given the node's lease up"
    );
}

#[tokio::test(start_paused = true)]
async fn a_node_with_a_ready_grace_marks_itself_not_ready_at_once_and_stops_accepting_only_when_the_grace_has_passed()
 {
    let grace = Duration::from_secs(2);

    let drained = Node::new()
        .await
        .accepting_for(grace)
        .drained(Duration::from_secs(30))
        .await;

    assert_eq!(drained.stopped_accepting_after, grace);
    assert_eq!(
        drained.steps,
        vec![
            DrainStep::MarkedNotReady,
            DrainStep::AcceptedForReadyGrace,
            DrainStep::StoppedAcceptingConnections,
            DrainStep::MovedCallStreams,
            DrainStep::WaitedForConnections { timed_out: false },
            DrainStep::StoppedHousekeeping,
            DrainStep::FlushedSpans { timed_out: false },
            DrainStep::LeftTheCluster { given_up: true },
        ]
    );
    assert_eq!(
        drained.readiness.failing(),
        vec![ReadinessCheck::NotDraining]
    );
}

#[tokio::test(start_paused = true)]
async fn a_node_without_a_ready_grace_stops_accepting_at_once_and_has_no_step_for_it() {
    let drained = Node::new().await.drained(Duration::from_secs(30)).await;

    assert_eq!(drained.stopped_accepting_after, Duration::ZERO);
    assert!(!drained.steps.contains(&DrainStep::AcceptedForReadyGrace));
}

#[tokio::test(start_paused = true)]
async fn the_lease_of_a_node_is_kept_through_a_ready_grace_longer_than_the_lease() {
    let grace = LEASE_TTL * 3;

    let drained = Node::new()
        .await
        .accepting_for(grace)
        .drained(Duration::from_secs(30))
        .await;

    assert_eq!(drained.absent_at, Vec::<Duration>::new());
    assert_eq!(drained.stopped_accepting_after, grace);
}
