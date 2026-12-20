use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::ManualClock;
use ostrel_backend::types::ClusterCounts;
use ostrel_backend::types::QueueGroup;
use ostrel_gateway_proto::identifiers::OpId;

use super::*;
use crate::metrics::BuildInfo;
use crate::test_backend::{FailingMethod, FakeBackend, FakeCall};
use crate::test_support::{backend_clock, group, local_clock};

const CREATE: &str = "acme.orders.v1.Orders/Create";
const A_MICROSECOND: Duration = Duration::from_micros(1);

fn op() -> OpId {
    CREATE.parse().expect("an op id")
}

fn counts(in_flight: u64) -> ClusterCounts {
    ClusterCounts {
        calls_in_flight: BTreeMap::from([(op(), in_flight)]),
        queue_depth: BTreeMap::from([((op(), QueueGroup::Group(group())), 2)]),
        registrations: BTreeMap::from([((op(), group()), 1)]),
        free_credits: BTreeMap::from([((op(), group()), 4)]),
    }
}

/// One node of a cluster: its id, its metrics and its own local clock.
struct Node {
    id: NodeId,
    metrics: Metrics,
    local: Arc<ManualClock>,
}

impl Node {
    fn new() -> Self {
        let id = NodeId::generate();
        Self {
            id,
            metrics: Metrics::new(
                id,
                true,
                &BuildInfo {
                    version: "1.2.3",
                    protocol: "ostrel.gateway.v1",
                },
            ),
            local: local_clock(),
        }
    }

    fn sampler<'a>(&'a self, backend: &'a FakeBackend) -> ClusterSampler<'a> {
        ClusterSampler::new(backend, &*self.local, self.id, &self.metrics)
    }

    /// The sample lines of the four gauges this node exposes.
    fn exposed(&self) -> Vec<String> {
        self.metrics
            .render()
            .lines()
            .filter(|line| {
                [
                    "ostrel_calls_in_flight",
                    "ostrel_queue_depth",
                    "ostrel_registrations",
                    "ostrel_responder_free_credits",
                ]
                .iter()
                .any(|name| line.starts_with(name))
            })
            .filter(|line| !line.starts_with('#'))
            .map(str::to_owned)
            .collect()
    }
}

fn shown_by_a_holder() -> Vec<String> {
    vec![
        "ostrel_calls_in_flight{op=\"acme.orders.v1.Orders/Create\"} 3".to_owned(),
        "ostrel_queue_depth{op=\"acme.orders.v1.Orders/Create\",group=\"eu\"} 2".to_owned(),
        "ostrel_registrations{op=\"acme.orders.v1.Orders/Create\",group=\"eu\"} 1".to_owned(),
        "ostrel_responder_free_credits{op=\"acme.orders.v1.Orders/Create\",group=\"eu\"} 4"
            .to_owned(),
    ]
}

fn fake() -> (FakeBackend, Arc<ManualClock>) {
    let clock = backend_clock();
    let backend = FakeBackend::new(Arc::clone(&clock));
    backend.set_cluster_counts(counts(3));
    (backend, clock)
}

#[tokio::test]
async fn the_lease_ttl_is_three_intervals_so_a_holder_survives_two_it_could_not_deliver() {
    assert_eq!(SAMPLER_LEASE_TTL, SAMPLE_INTERVAL * 3);
}

#[tokio::test]
async fn the_node_that_gets_the_lease_reads_the_counts_and_exposes_them() {
    let (backend, _clock) = fake();
    let node = Node::new();

    node.sampler(&backend).sample().await;

    assert_eq!(
        backend.take_calls(),
        vec![
            FakeCall::AcquireSampler {
                node: node.id,
                ttl: SAMPLER_LEASE_TTL
            },
            FakeCall::ClusterCounts,
        ]
    );
    assert_eq!(node.exposed(), shown_by_a_holder());
}

#[tokio::test]
async fn a_node_that_does_not_hold_the_lease_reads_nothing_and_exposes_none_of_the_four() {
    let (backend, _clock) = fake();
    let (holder, standby) = (Node::new(), Node::new());
    holder.sampler(&backend).sample().await;
    backend.take_calls();

    standby.sampler(&backend).sample().await;

    assert_eq!(
        backend.take_calls(),
        vec![FakeCall::AcquireSampler {
            node: standby.id,
            ttl: SAMPLER_LEASE_TTL
        }],
        "a standby asks for the lease and does not read the counts"
    );
    assert_eq!(standby.exposed(), Vec::<String>::new());
    assert_eq!(holder.exposed(), shown_by_a_holder());
}

#[tokio::test]
async fn a_node_that_lost_the_lease_takes_its_series_away_at_once() {
    let (backend, clock) = fake();
    let (first, second) = (Node::new(), Node::new());
    first.sampler(&backend).sample().await;
    clock.advance(SAMPLER_LEASE_TTL).expect("in range");
    second.sampler(&backend).sample().await;
    assert_eq!(second.exposed(), shown_by_a_holder());

    first.sampler(&backend).sample().await;

    assert_eq!(first.exposed(), Vec::<String>::new());
    assert_eq!(second.exposed(), shown_by_a_holder());
}

#[tokio::test]
async fn a_standby_takes_over_exactly_when_the_lease_of_a_crashed_holder_has_passed() {
    let (backend, clock) = fake();
    let (crashed, standby) = (Node::new(), Node::new());
    crashed.sampler(&backend).sample().await;

    clock
        .advance(SAMPLER_LEASE_TTL.saturating_sub(A_MICROSECOND))
        .expect("in range");
    standby.sampler(&backend).sample().await;
    assert_eq!(
        standby.exposed(),
        Vec::<String>::new(),
        "a microsecond before the lease ends it is still the crashed node's"
    );

    clock.advance(A_MICROSECOND).expect("in range");
    standby.sampler(&backend).sample().await;
    assert_eq!(standby.exposed(), shown_by_a_holder());
}

#[tokio::test]
async fn a_holder_whose_read_failed_takes_its_series_away_at_once_and_gives_the_lease_up() {
    let (backend, _clock) = fake();
    let (holder, standby) = (Node::new(), Node::new());
    holder.sampler(&backend).sample().await;
    assert_eq!(holder.exposed(), shown_by_a_holder());
    backend.fail(FailingMethod::ClusterCounts, 1);
    backend.take_calls();

    holder.sampler(&backend).sample().await;

    assert_eq!(
        holder.exposed(),
        Vec::<String>::new(),
        "a stale gauge is worse than none"
    );
    assert_eq!(
        backend.take_calls(),
        vec![
            FakeCall::AcquireSampler {
                node: holder.id,
                ttl: SAMPLER_LEASE_TTL
            },
            FakeCall::ClusterCounts,
            FakeCall::ReleaseSampler { node: holder.id },
        ]
    );
    standby.sampler(&backend).sample().await;
    assert_eq!(
        standby.exposed(),
        shown_by_a_holder(),
        "a node whose Backend path reads takes the lease a failing one gave up"
    );
}

#[tokio::test]
async fn a_holder_that_could_not_ask_for_the_lease_takes_its_series_away_at_once() {
    let (backend, _clock) = fake();
    let holder = Node::new();
    holder.sampler(&backend).sample().await;
    backend.fail(FailingMethod::AcquireSampler, 1);

    holder.sampler(&backend).sample().await;

    assert_eq!(holder.exposed(), Vec::<String>::new());
    holder.sampler(&backend).sample().await;
    assert_eq!(
        holder.exposed(),
        shown_by_a_holder(),
        "the next turn that is answered shows them again"
    );
}

#[tokio::test]
async fn a_holder_shows_what_each_reading_says_and_nothing_of_an_earlier_one() {
    let (backend, _clock) = fake();
    let node = Node::new();
    node.sampler(&backend).sample().await;

    backend.set_cluster_counts(ClusterCounts {
        calls_in_flight: BTreeMap::from([(op(), 9)]),
        ..ClusterCounts::default()
    });
    node.sampler(&backend).sample().await;

    assert_eq!(
        node.exposed(),
        vec!["ostrel_calls_in_flight{op=\"acme.orders.v1.Orders/Create\"} 9".to_owned()]
    );
}

#[tokio::test(start_paused = true)]
async fn the_sampler_samples_at_once_and_then_each_interval_of_the_node_clock() {
    let (backend, _clock) = fake();
    let node = Node::new();
    let sampler = node.sampler(&backend);
    let stop = tokio::sync::Notify::new();
    let asked = || {
        backend
            .take_calls()
            .iter()
            .filter(|call| matches!(call, FakeCall::AcquireSampler { .. }))
            .count()
    };
    let scenario = async {
        until_sleepers(&node.local, 2, "the sampler").await;
        let mut seen = vec![asked()];
        node.local
            .advance(SAMPLE_INTERVAL.saturating_sub(A_MICROSECOND))
            .expect("in range");
        seen.push(asked());
        node.local.advance(A_MICROSECOND).expect("in range");
        until_sleepers(&node.local, 2, "the sampler after its second turn").await;
        seen.push(asked());
        stop.notify_one();
        seen
    };

    let ((), seen) = tokio::join!(sampler.run_until(stop.notified()), scenario);

    assert_eq!(
        seen,
        vec![1, 0, 1],
        "one at once, none a microsecond short of the interval, one at it"
    );
}

#[tokio::test(start_paused = true)]
async fn a_holder_that_is_stopped_takes_its_series_away_and_gives_the_lease_up_at_once() {
    let (backend, _clock) = fake();
    let (holder, standby) = (Node::new(), Node::new());
    let sampler = holder.sampler(&backend);
    let stop = tokio::sync::Notify::new();
    let scenario = async {
        until_sleepers(&holder.local, 2, "the sampler").await;
        assert_eq!(holder.exposed(), shown_by_a_holder());
        stop.notify_one();
    };

    tokio::join!(sampler.run_until(stop.notified()), scenario);

    assert_eq!(holder.exposed(), Vec::<String>::new());
    standby.sampler(&backend).sample().await;
    assert_eq!(
        standby.exposed(),
        shown_by_a_holder(),
        "the standby takes the lease with no time passed"
    );
}

/// Moves the node's local clock by `by` and waits until the sampler, which the move woke, is waiting again.
fn local_time_passes(node: &Node, by: Duration) {
    node.local.advance(by).expect("in range");
}

/// Answers once what the sampler shows is hidden, which the sampler signals by clearing its deadline.
async fn until_hidden(sampler: &ClusterSampler<'_>) {
    sampler
        .shown_until
        .subscribe()
        .wait_for(Option::is_none)
        .await
        .expect("the sampler is alive");
}

/// Answers once the sampler shows a reading, which it signals by setting the deadline of what it shows.
async fn until_shown(sampler: &ClusterSampler<'_>) {
    sampler
        .shown_until
        .subscribe()
        .wait_for(Option::is_some)
        .await
        .expect("the sampler is alive");
}

#[tokio::test(start_paused = true)]
async fn a_holder_whose_ask_hangs_hides_before_its_lease_can_pass_and_before_the_standby_shows() {
    let (backend, backend_clock) = fake();
    let (holder, standby) = (Node::new(), Node::new());
    let sampler = holder.sampler(&backend);
    sampler.sample().await;
    assert_eq!(holder.exposed(), shown_by_a_holder());
    local_time_passes(&holder, SAMPLE_INTERVAL);
    let gate = backend.hold_next_acquire_sampler();
    backend.take_calls();

    let scenario = async {
        gate.entered().await;
        until_sleepers(&holder.local, 2, "the deadline of the holder's series").await;
        assert_eq!(
            holder.exposed(),
            shown_by_a_holder(),
            "still shown while the lease is certainly its own"
        );
        local_time_passes(
            &holder,
            SHOWN_FOR
                .saturating_sub(SAMPLE_INTERVAL)
                .saturating_sub(A_MICROSECOND),
        );
        tokio::task::yield_now().await;
        assert_eq!(
            holder.exposed(),
            shown_by_a_holder(),
            "a microsecond before the deadline"
        );
        local_time_passes(&holder, A_MICROSECOND);
        until_hidden(&sampler).await;

        backend_clock.advance(SAMPLER_LEASE_TTL).expect("in range");
        standby.sampler(&backend).sample().await;
        assert_eq!(standby.exposed(), shown_by_a_holder());
        assert_eq!(
            holder.exposed(),
            Vec::<String>::new(),
            "the holder was gone before the standby appeared"
        );
        gate.release();
    };

    tokio::join!(sampler.sample(), scenario);

    assert_eq!(holder.exposed(), Vec::<String>::new());
    assert_eq!(standby.exposed(), shown_by_a_holder());
}

#[tokio::test(start_paused = true)]
async fn a_holder_whose_read_hangs_hides_at_the_deadline_and_stays_hidden_when_it_answers_late() {
    let (backend, _backend_clock) = fake();
    let holder = Node::new();
    let sampler = holder.sampler(&backend);
    sampler.sample().await;
    local_time_passes(&holder, SAMPLE_INTERVAL);
    let gate = backend.hold_next_cluster_counts();

    let scenario = async {
        gate.entered().await;
        until_sleepers(&holder.local, 2, "the deadline of the holder's series").await;
        local_time_passes(&holder, SHOWN_FOR.saturating_sub(SAMPLE_INTERVAL));
        until_hidden(&sampler).await;
        local_time_passes(&holder, SAMPLE_INTERVAL);
        gate.release();
    };

    tokio::join!(sampler.sample(), scenario);

    assert_eq!(
        holder.exposed(),
        Vec::<String>::new(),
        "a reading that came after the deadline of its own ask is not shown"
    );
}

#[tokio::test(start_paused = true)]
async fn a_holder_whose_turn_ends_before_the_deadline_shows_the_new_reading_with_a_new_deadline() {
    let (backend, _backend_clock) = fake();
    let holder = Node::new();
    let sampler = holder.sampler(&backend);
    sampler.sample().await;
    local_time_passes(&holder, SAMPLE_INTERVAL);
    sampler.sample().await;

    local_time_passes(&holder, Duration::from_secs(7));
    let gate = backend.hold_next_acquire_sampler();
    let scenario = async {
        gate.entered().await;
        until_sleepers(&holder.local, 2, "the deadline of the holder's series").await;
        assert_eq!(
            holder.exposed(),
            shown_by_a_holder(),
            "the second turn renewed the deadline, so the old one no longer hides"
        );
        gate.release();
    };

    tokio::join!(sampler.sample(), scenario);

    assert_eq!(holder.exposed(), shown_by_a_holder());
}

async fn until_sleepers(clock: &ManualClock, wanted: usize, who: &str) {
    for _ in 0..10_000 {
        if clock.sleepers() == wanted {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("{who}: {wanted} waits on the clock never held");
}

#[tokio::test(start_paused = true)]
async fn a_reading_a_slow_turn_showed_is_hidden_at_the_deadline_of_its_ask_while_the_loop_waits() {
    let (backend, _backend_clock) = fake();
    let holder = Node::new();
    let sampler = holder.sampler(&backend);
    let gate = backend.hold_next_acquire_sampler();
    let stop = tokio::sync::Notify::new();
    let scenario = async {
        gate.entered().await;
        local_time_passes(&holder, Duration::from_secs(7));
        gate.release();
        until_shown(&sampler).await;
        until_sleepers(
            &holder.local,
            2,
            "the loop waiting for its next turn and the deadline of what is shown",
        )
        .await;
        local_time_passes(
            &holder,
            Duration::from_secs(3).saturating_sub(A_MICROSECOND),
        );
        assert_eq!(
            holder.exposed(),
            shown_by_a_holder(),
            "a microsecond before the deadline of the ask"
        );
        local_time_passes(&holder, A_MICROSECOND);
        until_hidden(&sampler).await;
        stop.notify_one();
    };

    tokio::join!(sampler.run_until(stop.notified()), scenario);

    assert_eq!(holder.exposed(), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn a_reading_shown_before_the_loop_starts_is_hidden_at_its_deadline_by_the_deadline_alone() {
    let (backend, _backend_clock) = fake();
    let holder = Node::new();
    let sampler = holder.sampler(&backend);
    sampler.sample().await;
    assert_eq!(holder.exposed(), shown_by_a_holder());
    let scenario = async {
        until_sleepers(&holder.local, 1, "the deadline of what is shown").await;
        local_time_passes(&holder, SHOWN_FOR.saturating_sub(A_MICROSECOND));
        assert_eq!(holder.exposed(), shown_by_a_holder());
        local_time_passes(&holder, A_MICROSECOND);
        until_hidden(&sampler).await;
    };

    tokio::select! {
        never = sampler.keep_the_deadline() => match never {},
        () = scenario => {}
    }

    assert_eq!(holder.exposed(), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn a_turn_whose_ask_never_answers_is_dropped_at_the_deadline_of_its_ask_and_the_loop_takes_the_next_turn()
 {
    let (backend, _backend_clock) = fake();
    let holder = Node::new();
    let sampler = holder.sampler(&backend);
    let gate = backend.hold_next_acquire_sampler();
    let stop = tokio::sync::Notify::new();
    let scenario = async {
        gate.entered().await;
        until_sleepers(&holder.local, 1, "the bound of the turn").await;
        local_time_passes(&holder, SHOWN_FOR);
        until_sleepers(&holder.local, 1, "the loop waiting for its next turn").await;
        backend.take_calls();
        local_time_passes(&holder, SAMPLE_INTERVAL);
        until_shown(&sampler).await;
        assert_eq!(
            backend.take_calls(),
            vec![
                FakeCall::AcquireSampler {
                    node: holder.id,
                    ttl: SAMPLER_LEASE_TTL
                },
                FakeCall::ClusterCounts,
            ]
        );
        stop.notify_one();
    };

    tokio::join!(sampler.run_until(stop.notified()), scenario);
}

#[tokio::test(start_paused = true)]
async fn a_turn_whose_read_never_answers_is_dropped_at_the_deadline_of_its_ask_and_the_loop_takes_the_next_turn()
 {
    let (backend, _backend_clock) = fake();
    let holder = Node::new();
    let sampler = holder.sampler(&backend);
    let gate = backend.hold_next_cluster_counts();
    let stop = tokio::sync::Notify::new();
    let scenario = async {
        gate.entered().await;
        until_sleepers(&holder.local, 1, "the bound of the turn").await;
        local_time_passes(&holder, SHOWN_FOR);
        until_sleepers(&holder.local, 1, "the loop waiting for its next turn").await;
        backend.take_calls();
        local_time_passes(&holder, SAMPLE_INTERVAL);
        until_shown(&sampler).await;
        assert_eq!(
            backend.take_calls(),
            vec![
                FakeCall::AcquireSampler {
                    node: holder.id,
                    ttl: SAMPLER_LEASE_TTL
                },
                FakeCall::ClusterCounts,
            ]
        );
        stop.notify_one();
    };

    tokio::join!(sampler.run_until(stop.notified()), scenario);
}

#[tokio::test(start_paused = true)]
async fn a_node_asked_to_stop_while_its_turn_hangs_gives_the_lease_up_and_stops() {
    let (backend, _backend_clock) = fake();
    let holder = Node::new();
    let sampler = holder.sampler(&backend);
    let gate = backend.hold_next_acquire_sampler();
    let stop = tokio::sync::Notify::new();
    let scenario = async {
        gate.entered().await;
        backend.take_calls();
        stop.notify_one();
    };

    let ended = tokio::time::timeout(Duration::from_secs(600), async {
        tokio::join!(sampler.run_until(stop.notified()), scenario);
    })
    .await;

    assert_eq!(ended, Ok(()));
    assert_eq!(
        backend.take_calls(),
        vec![FakeCall::ReleaseSampler { node: holder.id }]
    );
}
