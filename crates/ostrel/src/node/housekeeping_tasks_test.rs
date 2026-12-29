//! The loops of a node on a runtime with several workers: a pass of one reaper or sweeper kind that holds its
//! thread is no reason for any other loop of the node to wait.

use ostrel_config::UserTokens;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::conformance::{FaultyBackend, PassOf};
use ostrel_backend::types::{ClaimId, ExpiryKind, NodeInfo, SweepKind};
use ostrel_backend::{Backend, Clock, ManualClock};
use ostrel_backend_memory::MemoryBackend;
use ostrel_config::{BackendKind, ClusterConfig, ConfigDuration, SecretSource};
use ostrel_core::cluster_sampler::ClusterSampler;
use ostrel_core::metrics::{BuildInfo, Metrics};
use ostrel_core::node_clock::NodeClock;
use ostrel_core::node_lease::{HEARTBEAT_INTERVAL, LEASE_TTL, NodeLease};
use ostrel_core::reapers::Reapers;
use ostrel_core::sweepers::SWEPT;
use ostrel_registry::ContractRules;
use ostrel_registry::latest_revisions::LatestRevisions;
use ostrel_values::{NodeId, Ts};

use super::drain::Switch;
use super::metered_backend::MeteredBackend;
use super::readiness::{Readiness, ReadinessCheck};
use super::{Loops, housekeeping_loops};
use crate::config_check::{CheckedConfig, Secrets};
use crate::dev::settings::DevSettings;

const SECOND: Duration = Duration::from_secs(1);

const A_MICROSECOND: Duration = Duration::from_micros(1);

fn start() -> Ts {
    Ts::try_from(1_800_000_000_000_000).expect("an instant")
}

fn nothing() -> SecretSource<'static> {
    SecretSource {
        env_var: &|_| None,
        read_file: &|_| Err(io::Error::from(io::ErrorKind::NotFound)),
    }
}

/// How long a block may hold a thread before a watchdog thread of the operating system releases it. A real-time
/// bound on a hang only: a loop that blocks the very thread that polls the scenario's own bound would hold the
/// test for ever, and released, it lets the scenario fail on what it saw.
const WATCHDOG: Duration = Duration::from_secs(20);

/// Releases a block when it is dropped, so that a scenario that fails never leaves a thread of the runtime held,
/// and after [`WATCHDOG`] from a thread of the operating system if it is held that long.
struct ReleasedOnDrop {
    block: Arc<ostrel_backend::conformance::Block>,
    _scenario_over: std::sync::mpsc::Sender<()>,
}

impl ReleasedOnDrop {
    fn new(block: Arc<ostrel_backend::conformance::Block>) -> Self {
        let (scenario_over, over) = std::sync::mpsc::channel::<()>();
        let watched = Arc::clone(&block);
        drop(std::thread::spawn(move || {
            if over.recv_timeout(WATCHDOG) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                watched.release();
            }
        }));
        Self {
            block,
            _scenario_over: scenario_over,
        }
    }
}

impl Drop for ReleasedOnDrop {
    fn drop(&mut self) {
        self.block.release();
    }
}

/// A node's housekeeping as `run` assembles it, on a manual clock and a Backend whose passes a test can hold,
/// panic or block, with the node's metrics counting what its Backend did.
struct World {
    faulty: &'static FaultyBackend<MemoryBackend>,
    clock: Arc<ManualClock>,
    metrics: Arc<Metrics>,
    readiness: Arc<Readiness>,
    switch: Switch,
    metered: &'static MeteredBackend,
    synced: &'static NodeClock,
    lease: &'static NodeLease<'static>,
    latest: &'static LatestRevisions,
    config: ClusterConfig,
    id: NodeId,
}

impl World {
    async fn new() -> Self {
        let clock = Arc::new(ManualClock::new(start()));
        let faulty: &'static FaultyBackend<MemoryBackend> = Box::leak(Box::new(
            FaultyBackend::new(MemoryBackend::new(Arc::clone(&clock) as Arc<dyn Clock>)),
        ));
        let synced: &'static NodeClock = Box::leak(Box::new(
            NodeClock::sync(Arc::clone(&clock) as Arc<dyn Clock>, faulty)
                .await
                .expect("the in-memory backend answers"),
        ));
        let id = NodeId::generate();
        let metrics = Arc::new(Metrics::new(
            id,
            false,
            &BuildInfo {
                version: "test",
                protocol: "ostrel.gateway.v1",
            },
        ));
        let metered: &'static MeteredBackend = Box::leak(Box::new(MeteredBackend::new(
            faulty,
            synced,
            Arc::clone(&metrics),
        )));
        let lease: &'static NodeLease<'static> = Box::leak(Box::new(NodeLease::new(
            metered,
            synced.local(),
            NodeInfo {
                node_id: id,
                version: "0.1.0".to_owned(),
                started_at: start(),
                counts: None,
                lease_ends_at: None,
            },
        )));
        lease.renew().await.expect("the lease is taken");
        let mut checked = CheckedConfig::of_reading(
            DevSettings::built_in().config,
            UserTokens::ReadUnverified,
            Secrets::Skip,
            &nothing(),
        )
        .expect("the dev config holds");
        checked.config.housekeeping.sweep_interval = ConfigDuration::from_secs(1);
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
            faulty,
            clock,
            metrics,
            readiness,
            switch: Switch::new(),
            metered,
            synced,
            lease,
            latest,
            config: checked.config,
            id,
        }
    }

    /// What the exposition says a series adds up to, zero where it has none yet.
    fn total(&self, name: &str, labels: &[(&str, &str)]) -> f64 {
        let exposition = self.metrics.render();
        exposition
            .lines()
            .filter(|line| line.starts_with(&format!("{name}{{")))
            .filter(|line| {
                labels
                    .iter()
                    .all(|(key, value)| line.contains(&format!("{key}=\"{value}\"")))
            })
            .map(|line| {
                line.rsplit_once(' ')
                    .expect("a series ends in its value")
                    .1
                    .parse::<f64>()
                    .expect("the value is a number")
            })
            .sum()
    }

    fn reaper_passes(&self, kind: ExpiryKind) -> f64 {
        self.total(
            "ostrel_reaper_passes_total",
            &[("kind", ostrel_core::metrics::expiry_kind_label(kind))],
        )
    }

    fn sweeper_passes(&self, kind: SweepKind) -> f64 {
        self.total(
            "ostrel_sweeper_passes_total",
            &[("kind", ostrel_core::metrics::sweep_kind_label(kind))],
        )
    }

    fn backend_calls(&self, method: &str) -> f64 {
        self.total(
            "ostrel_backend_requests_seconds_count",
            &[("method", method)],
        )
    }

    /// Runs the node's housekeeping and `scenario` together until `scenario` ends, the loops being driven on
    /// the thread of the test and every task they start on the workers of the runtime.
    async fn running<T>(&self, scenario: impl Future<Output = T>) -> T {
        let sampler =
            ClusterSampler::new(self.metered, self.synced.local(), self.id, &self.metrics);
        let loops = housekeeping_loops(Loops {
            shards: None,
            kinds_report: Arc::new(crate::node::kind_tasks::KindsReport::new(Arc::clone(
                &self.metrics,
            ))),
            backend: self.metered,
            clock: self.synced,
            latest: self.latest,
            lease: self.lease,
            config: &self.config,
            readiness: Arc::clone(&self.readiness),
            node_id: self.id,
            kind: BackendKind::Memory,
            stop: self.switch.stopper(),
            metrics: Arc::clone(&self.metrics),
            cluster_sampler: &sampler,
            retry_queue: ostrel_core::dispatch::retry_timers::retry_timers().1,
            retry_timers: ostrel_core::dispatch::retry_timers::RetryTimers::disconnected(),
            draws: crate::node::draws::Draws::RANDOM,
            stops: ostrel_core::stop_notices::StopNotices::new(),
        });
        let mut loops = std::pin::pin!(loops);
        let outcome = tokio::select! {
            () = &mut loops => panic!("the housekeeping ended before the scenario did"),
            outcome = tokio::time::timeout(Duration::from_secs(60), scenario) => {
                outcome.expect("the scenario reached what it waited for")
            }
        };
        self.switch.flip();
        outcome
    }

    /// Moves the clock while no timed claim or acknowledgement is between its work and the reading of its time.
    async fn advance(&self, by: Duration) {
        let _still = self.faulty.faults().hold_clock_still().await;
        self.clock.advance(by).expect("the clock advances");
    }

    /// Moves the clock a second at a time, giving the loops the workers' time between the moves, until `done`.
    async fn moving_until(&self, done: impl Fn(&Self) -> bool) {
        while !done(self) {
            self.advance(SECOND).await;
            for _ in 0..100 {
                tokio::task::yield_now().await;
            }
        }
    }

    /// Moves the clock by `by` and waits until the node's own heartbeat has caught up with it, so that the
    /// node's lease never runs out in the middle of a scenario that is not about it: the lease lasts
    /// `LEASE_TTL` from a renewal and the heartbeat renews every `HEARTBEAT_INTERVAL`, so it has caught up while
    /// at least the difference of the two is left of it.
    async fn advance_keeping_the_node_alive(&self, by: Duration) {
        self.advance(by).await;
        let needed = LEASE_TTL
            .checked_sub(HEARTBEAT_INTERVAL)
            .expect("the lease outlasts a heartbeat");
        loop {
            let left = self.own_lease_left().await;
            if left.is_some_and(|left| left >= needed) {
                return;
            }
            tokio::task::yield_now().await;
        }
    }

    /// How much of its lease the node has left on the Backend's clock; none while the Backend lists no such node.
    async fn own_lease_left(&self) -> Option<Duration> {
        let nodes = self
            .faulty
            .nodes()
            .await
            .expect("the in-memory backend answers");
        let ends_at = nodes
            .into_iter()
            .find(|node| node.node_id == self.id)?
            .lease_ends_at?;
        let left = ends_at.unix_micros() - self.clock.now().unix_micros();
        Some(Duration::from_micros(u64::try_from(left).unwrap_or(0)))
    }

    /// Moves the clock a second at a time, as `advance_keeping_the_node_alive` does, until `done`.
    async fn moving_alive_until(&self, done: impl Fn(&Self) -> bool) {
        while !done(self) {
            self.advance_keeping_the_node_alive(SECOND).await;
        }
    }

    /// Moves the clock to `target` a second at a time, as `advance_keeping_the_node_alive` does; the last step
    /// is as short as it takes to land on it.
    async fn moving_alive_to(&self, target: Ts) {
        loop {
            let left = target.unix_micros() - self.clock.now().unix_micros();
            let Ok(left) = u64::try_from(left) else {
                return;
            };
            if left == 0 {
                return;
            }
            self.advance_keeping_the_node_alive(SECOND.min(Duration::from_micros(left)))
                .await;
        }
    }

    /// Whether every loop but `held` has passed, the lease has renewed and the sampler has sampled.
    fn everything_but(&self, held: PassOf) -> bool {
        let reapers = Reapers::KINDS
            .iter()
            .filter(|kind| PassOf::Reaper(**kind) != held)
            .all(|kind| self.reaper_passes(*kind) >= 1.0);
        let sweepers = SWEPT
            .iter()
            .filter(|kind| PassOf::Sweeper(**kind) != held)
            .all(|kind| self.sweeper_passes(*kind) >= 1.0);
        reapers
            && sweepers
            && self.backend_calls("node_heartbeat") >= 2.0
            && self.backend_calls("cluster_counts") >= 2.0
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reaper_pass_that_holds_its_thread_stops_no_other_reaper_sweeper_lease_or_sampler() {
    for held in Reapers::KINDS {
        let world = World::new().await;
        let block = ReleasedOnDrop::new(world.faulty.faults().block_pass_of(PassOf::Reaper(held)));

        world
            .running(async {
                world
                    .moving_until(|world| world.everything_but(PassOf::Reaper(held)))
                    .await;
                block.block.until_entered(1).await;
                assert_eq!(
                    world.reaper_passes(held),
                    0.0,
                    "the {held} pass is still held, and every other loop passed around it"
                );
            })
            .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sweep_that_holds_its_thread_stops_no_reaper_no_other_sweeper_the_lease_or_the_sampler() {
    for held in SWEPT {
        let world = World::new().await;
        let block = ReleasedOnDrop::new(world.faulty.faults().block_pass_of(PassOf::Sweeper(held)));

        world
            .running(async {
                world
                    .moving_until(|world| world.everything_but(PassOf::Sweeper(held)))
                    .await;
                block.block.until_entered(1).await;
                assert_eq!(
                    world.sweeper_passes(held),
                    0.0,
                    "the {held:?} sweep is still held, and every other loop passed around it"
                );
            })
            .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reaper_kind_whose_pass_panics_is_started_again_and_the_others_are_never_stopped() {
    let world = World::new().await;
    let kind = ExpiryKind::Queue;
    world.faulty.faults().panic_pass_of(PassOf::Reaper(kind), 2);

    world
        .running(async {
            world
                .moving_until(|world| {
                    world.reaper_passes(kind) >= 1.0 && world.everything_but(PassOf::Reaper(kind))
                })
                .await;
        })
        .await;

    assert_eq!(world.readiness.failing(), Vec::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sweeper_kind_whose_pass_panics_is_started_again_and_the_others_are_never_stopped() {
    let world = World::new().await;
    let kind = SweepKind::Calls;
    world
        .faulty
        .faults()
        .panic_pass_of(PassOf::Sweeper(kind), 2);

    world
        .running(async {
            world
                .moving_until(|world| {
                    world.sweeper_passes(kind) >= 1.0 && world.everything_but(PassOf::Sweeper(kind))
                })
                .await;
        })
        .await;

    assert_eq!(world.readiness.failing(), Vec::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reaper_kind_that_panics_again_and_again_is_given_up_and_the_node_says_so_while_the_rest_run()
 {
    let world = World::new().await;
    let kind = ExpiryKind::Queue;
    world
        .faulty
        .faults()
        .panic_pass_of(PassOf::Reaper(kind), 1_000);

    world
        .running(async {
            world
                .moving_until(|world| {
                    world.readiness.failing() == vec![ReadinessCheck::TasksRunning]
                        && world.everything_but(PassOf::Reaper(kind))
                })
                .await;
        })
        .await;

    assert_eq!(world.reaper_passes(kind), 0.0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reaper_pass_that_panics_holding_a_claim_leaves_its_entries_to_come_due_after_the_claim_ttl()
 {
    let world = World::new().await;
    let ghost = NodeId::generate();
    let ghost_lease = NodeLease::new(
        world.faulty,
        world.synced.local(),
        NodeInfo {
            node_id: ghost,
            version: "0.1.0".to_owned(),
            started_at: start(),
            counts: None,
            lease_ends_at: None,
        },
    );
    ghost_lease
        .renew()
        .await
        .expect("the ghost's lease is taken");
    world
        .faulty
        .faults()
        .panic_after_claim_of(ExpiryKind::NodeLease, 1);

    world
        .running(async {
            world
                .moving_alive_until(|world| {
                    world
                        .faulty
                        .faults()
                        .claimed_at_of(ExpiryKind::NodeLease)
                        .is_some()
                })
                .await;
            let claimed_at = world
                .faulty
                .faults()
                .claimed_at_of(ExpiryKind::NodeLease)
                .expect("the claim that panicked took its entries");
            let a_microsecond_short_of_the_ttl = Ts::try_from(
                claimed_at.unix_micros()
                    + i64::try_from(ostrel_core::reapers::CLAIM_TTL.as_micros())
                        .expect("a duration in range")
                    - i64::try_from(A_MICROSECOND.as_micros()).expect("a duration in range"),
            )
            .expect("an instant");
            world.moving_alive_to(a_microsecond_short_of_the_ttl).await;
            let claimable = world
                .faulty
                .inner()
                .claim_expired(
                    ClaimId::generate(),
                    ExpiryKind::NodeLease,
                    10,
                    ostrel_core::reapers::CLAIM_TTL,
                )
                .await
                .expect("the in-memory backend answers");
            assert_eq!(
                claimable,
                Vec::new(),
                "the entry of the lost node is still hidden by the claim that panicked, a microsecond before its ttl is over"
            );
            world
                .moving_alive_until(|world| {
                    world
                        .faulty
                        .faults()
                        .acked_at_of(ExpiryKind::NodeLease)
                        .is_some()
                })
                .await;
            world
                .moving_alive_until(|world| world.readiness.failing().is_empty())
                .await;
        })
        .await;

    assert_eq!(world.readiness.failing(), Vec::new());
    let claimed_at = world
        .faulty
        .faults()
        .claimed_at_of(ExpiryKind::NodeLease)
        .expect("the claim that panicked took its entries");
    let handled_at = world
        .faulty
        .faults()
        .acked_at_of(ExpiryKind::NodeLease)
        .expect("the entry of the lost node was acknowledged");
    let held_for = Duration::from_micros(
        u64::try_from(handled_at.unix_micros() - claimed_at.unix_micros())
            .expect("time moved forward"),
    );
    assert!(
        held_for >= ostrel_core::reapers::CLAIM_TTL,
        "the entry of the lost node came due again {held_for:?} after the claim that panicked, before the claim ttl"
    );
}
