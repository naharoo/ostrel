//! Two embedded nodes on one Backend and one clock: the lease of the sampler is held by one of them, passes to the other when
//! the holder drains, and when the holder leaves it behind, only once the lease has run out on the Backend's clock.
//!
//! The waits of the sampler are announced as one loop of the process, which both nodes share, so a move of the
//! clocks is ordered on the number of times the loop has gone to sleep: every node that samples sleeps once
//! after each move, and a move is made once every live node has slept after the one before.

use std::error::Error;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use ostrel::dev::settings::DevSettings;
use ostrel::node::embedding::Embedding;
use ostrel_backend::types::SamplerLease;
use ostrel_backend::{Backend, Clock, ManualClock, SystemClock};
use ostrel_core::armed_waits::{CLUSTER_SAMPLER_LABEL, Waits};
use ostrel_core::cluster_sampler::{SAMPLE_INTERVAL, SAMPLER_LEASE_TTL};
use ostrel_proto::identifiers::NodeId;

use super::*;
use crate::stall::within;
use crate::tapped_backend::{Tap, TappedBackend};

type TestResult = Result<(), Box<dyn Error>>;

const PATIENCE: Duration = Duration::from_secs(40);

/// One node of the cluster, and what it passed the Backend.
struct Sampling {
    node: Node,
    tap: Arc<Tap>,
}

/// The nodes of a cluster, which share one clock and the Backend the first of them opened.
struct Cluster {
    backend: Arc<OnceLock<Arc<dyn Backend>>>,
    clock: Arc<ManualClock>,
    nodes: Vec<Sampling>,
}

impl Cluster {
    fn of_no_node() -> Self {
        Self {
            backend: Arc::default(),
            clock: Arc::new(ManualClock::new(SystemClock.now())),
            nodes: Vec::new(),
        }
    }

    /// Starts one more node on the shared Backend, and answers once it has asked for the lease.
    async fn join(&mut self) -> TestResult {
        let tap = Arc::new(Tap::default());
        let (embedding, bound) = Embedding::on(Arc::clone(&self.clock) as Arc<dyn Clock>);
        let shared = Arc::clone(&self.backend);
        let tapped = Arc::clone(&tap);
        let embedding = embedding.decorating(Box::new(move |opened| {
            let backend = shared.get_or_init(|| Arc::from(opened));
            Box::new(TappedBackend::sharing(Arc::clone(backend), tapped))
        }));
        let settings = DevSettings::built_in().on_free_ports();
        let node = Node::start_embedded(settings, embedding, bound).await?;
        within(
            "the node asking for the lease",
            PATIENCE,
            tap.until(|tap| (!lock(&tap.sampler_asked).is_empty()).then_some(())),
        )
        .await?;
        self.nodes.push(Sampling { node, tap });
        Ok(())
    }

    /// Moves the clock the Backend and every node read by `by`.
    fn move_clock(&self, by: Duration) -> TestResult {
        self.clock.advance(by)?;
        Ok(())
    }
}

fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// How many times the sampler loops of the process have gone to sleep.
fn sleeps() -> u64 {
    Waits::process()
        .snapshot()
        .into_iter()
        .filter(|(slot, _armed)| slot.label == CLUSTER_SAMPLER_LABEL)
        .map(|(_slot, armed)| armed.generation)
        .sum()
}

/// Answers once the sampler loops have gone to sleep `total` times.
async fn until_slept(total: u64) -> TestResult {
    within("every sampler loop asleep", PATIENCE, async {
        while sleeps() < total {
            tokio::task::yield_now().await;
        }
    })
    .await
    .map_err(|stalled| {
        format!(
            "{stalled}: the loops slept {} times, {total} were awaited",
            sleeps()
        )
    })?;
    Ok(())
}

/// What every ask of `sampling` has been answered, in order.
fn answers_of(sampling: &Sampling) -> Vec<SamplerLease> {
    lock(&sampling.tap.sampler_asked)
        .iter()
        .map(|(_asker, lease)| *lease)
        .collect()
}

fn asker_of(sampling: &Sampling) -> Option<NodeId> {
    lock(&sampling.tap.sampler_asked)
        .first()
        .map(|(asker, _lease)| *asker)
}

fn latest(sampling: &Sampling) -> Option<SamplerLease> {
    answers_of(sampling).last().copied()
}

/// Answers once `sampling` has been answered `count` times.
async fn until_asked(sampling: &Sampling, count: usize) -> TestResult {
    within(
        "the node asked for the lease again",
        PATIENCE,
        sampling
            .tap
            .until(|tap| (lock(&tap.sampler_asked).len() >= count).then_some(())),
    )
    .await?;
    Ok(())
}

/// A cluster of two nodes that have both asked for the lease and gone to sleep, whose holder is the first answer
/// of the one that was told it holds the lease: its index, and the next total of sleeps to wait for.
async fn two_nodes_asleep() -> Result<(Cluster, usize, u64), Box<dyn Error>> {
    let mut cluster = Cluster::of_no_node();
    cluster.join().await?;
    cluster.join().await?;
    until_slept(2).await?;
    let holder = cluster
        .nodes
        .iter()
        .position(|sampling| answers_of(sampling).contains(&SamplerLease::Held))
        .ok_or("no node was told it holds the lease")?;
    Ok((cluster, holder, 2))
}

#[tokio::test(flavor = "multi_thread")]
async fn of_two_nodes_on_one_backend_one_holds_the_lease_and_the_other_is_told_who_does_and_a_turn_each_interval_changes_neither()
-> TestResult {
    let (cluster, holder, slept) = two_nodes_asleep().await?;
    let standby = 1 - holder;
    let holder_id = asker_of(&cluster.nodes[holder]).ok_or("the holder asked")?;
    let asked: Vec<usize> = cluster.nodes.iter().map(|n| answers_of(n).len()).collect();

    cluster.move_clock(SAMPLE_INTERVAL)?;
    until_asked(&cluster.nodes[holder], asked[holder] + 1).await?;
    until_asked(&cluster.nodes[standby], asked[standby] + 1).await?;
    until_slept(slept + 2).await?;

    assert_eq!(latest(&cluster.nodes[holder]), Some(SamplerLease::Held));
    assert_eq!(
        latest(&cluster.nodes[standby]),
        Some(SamplerLease::HeldBy(holder_id)),
        "the other node is told the node that holds the lease"
    );
    assert!(
        !answers_of(&cluster.nodes[standby]).contains(&SamplerLease::Held),
        "the node that does not hold the lease was never told it does"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_holder_that_drains_gives_the_lease_up_and_the_standby_holds_it_at_its_next_turn()
-> TestResult {
    let (mut cluster, holder, slept) = two_nodes_asleep().await?;
    let holder_id = asker_of(&cluster.nodes[holder]).ok_or("the holder asked")?;
    let leaving = cluster.nodes.remove(holder);
    let standby = &cluster.nodes[0];
    let asked = answers_of(standby).len();

    leaving.node.shutdown().await?;
    let released = lock(&leaving.tap.sampler_released).clone();
    cluster.move_clock(SAMPLE_INTERVAL)?;
    let standby = &cluster.nodes[0];
    until_asked(standby, asked + 1).await?;
    until_slept(slept + 1).await?;

    assert_eq!(
        released,
        vec![holder_id],
        "the holder gave its lease up once"
    );
    assert_eq!(
        latest(standby),
        Some(SamplerLease::Held),
        "the standby holds the lease the holder gave up, one interval later"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_holder_that_leaves_its_lease_behind_keeps_it_until_the_ttl_has_run_out_on_the_backend_clock()
-> TestResult {
    let (mut cluster, holder, slept) = two_nodes_asleep().await?;
    let holder_id = asker_of(&cluster.nodes[holder]).ok_or("the holder asked")?;
    cluster.nodes[holder]
        .tap
        .keeps_released_samplers
        .store(true, Ordering::SeqCst);
    let leaving = cluster.nodes.remove(holder);
    let asked = answers_of(&cluster.nodes[0]).len();
    leaving.node.shutdown().await?;
    let mut answers = Vec::new();
    let mut slept = slept;
    let mut moved = Duration::ZERO;

    for step in [SAMPLE_INTERVAL, SAMPLE_INTERVAL] {
        cluster.move_clock(step)?;
        moved += step;
        let standby = &cluster.nodes[0];
        until_asked(standby, asked + answers.len() + 1).await?;
        slept += 1;
        until_slept(slept).await?;
        answers.push(latest(standby));
    }
    assert!(
        moved < SAMPLER_LEASE_TTL,
        "the two moves stay inside the lease the holder left"
    );
    cluster.move_clock(SAMPLER_LEASE_TTL)?;
    let standby = &cluster.nodes[0];
    until_asked(standby, asked + answers.len() + 1).await?;
    answers.push(latest(standby));

    assert_eq!(
        answers,
        vec![
            Some(SamplerLease::HeldBy(holder_id)),
            Some(SamplerLease::HeldBy(holder_id)),
            Some(SamplerLease::Held),
        ],
        "the lease a holder left stays its own while it has not run out, and the standby takes it once it has"
    );
    assert_eq!(lock(&leaving.tap.sampler_released).clone(), vec![holder_id]);
    Ok(())
}
