use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ostrel_backend::conformance::FaultyBackend;
use ostrel_backend::{ManualClock, SystemClock, instant_after};
use ostrel_backend_memory::MemoryBackend;
use ostrel_proto::identifiers::Ts;

use super::*;
use crate::node::readiness::ReadinessCheck;

/// A node that met every condition of its startup but the one a probe of the Backend decides.
fn readiness_waiting_for_the_backend(clock: &Arc<ManualClock>) -> Readiness {
    let readiness = Readiness::starting(Arc::clone(clock) as Arc<dyn Clock>);
    for check in ReadinessCheck::ALL {
        if check != ReadinessCheck::BackendReachable {
            readiness.satisfy(check);
        }
    }
    readiness
}

#[tokio::test]
async fn a_probe_the_backend_answers_makes_the_node_ready() {
    let backend = MemoryBackend::new(Arc::new(SystemClock));
    let clock = Arc::new(a_clock());
    let readiness = readiness_waiting_for_the_backend(&clock);

    let probed = probe_once(&backend, &readiness).await;

    assert_eq!(probed.map_err(|error| error.to_string()), Ok(()));
    assert_eq!(readiness.failing(), Vec::new());
}

#[tokio::test]
async fn a_probe_the_backend_does_not_answer_leaves_the_node_unready_and_says_why() {
    let backend = FaultyBackend::new(MemoryBackend::new(Arc::new(SystemClock)));
    backend.faults().make_unavailable(1);
    let clock = Arc::new(a_clock());
    let readiness = readiness_waiting_for_the_backend(&clock);

    let probed = probe_once(&backend, &readiness).await;

    assert_eq!(
        probed.map_err(|error| error.to_string()),
        Err("backend operation not executed".to_owned())
    );
    assert_eq!(readiness.failing(), vec![ReadinessCheck::BackendReachable]);
}

const A_MICROSECOND: Duration = Duration::from_micros(1);

fn a_clock() -> ManualClock {
    ManualClock::new(Ts::try_from(1_800_000_000_000_000).expect("an instant"))
}

/// Lets the loop under test run until it waits on `clock`. Nothing but the clock can end the wait, so the
/// yields are a failure bound that says what never happened, not a duration anything is ordered by.
async fn until_waiting_on(clock: &ManualClock) {
    for _ in 0..10_000 {
        if clock.sleepers() == 1 {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("the loop never waited on the clock it was given");
}

#[tokio::test(start_paused = true)]
async fn a_repeated_warning_is_given_at_once_and_then_when_the_clock_reaches_each_interval() {
    let given = AtomicUsize::new(0);
    let every = Duration::from_secs(10);
    let clock = a_clock();
    let stop = tokio::sync::Notify::new();
    let scenario = async {
        until_waiting_on(&clock).await;
        let mut seen = vec![given.load(Ordering::Relaxed)];
        clock
            .advance(
                every
                    .checked_sub(A_MICROSECOND)
                    .expect("the interval is longer"),
            )
            .unwrap();
        seen.push(given.load(Ordering::Relaxed));
        assert_eq!(clock.sleepers(), 1, "the warning is still waiting, unwoken");
        clock.advance(A_MICROSECOND).unwrap();
        until_waiting_on(&clock).await;
        seen.push(given.load(Ordering::Relaxed));
        clock
            .advance(
                every
                    .checked_sub(A_MICROSECOND)
                    .expect("the interval is longer"),
            )
            .unwrap();
        seen.push(given.load(Ordering::Relaxed));
        clock.advance(A_MICROSECOND).unwrap();
        until_waiting_on(&clock).await;
        seen.push(given.load(Ordering::Relaxed));
        stop.notify_one();
        seen
    };

    let ((), seen) = tokio::join!(
        repeat(
            &clock,
            every,
            || {
                let _given = given.fetch_add(1, Ordering::Relaxed);
            },
            stop.notified(),
        ),
        scenario
    );

    assert_eq!(
        seen,
        vec![1, 1, 2, 2, 3],
        "at once, none a microsecond short of the interval, one at it, and so again"
    );
}

#[tokio::test(start_paused = true)]
async fn a_repeated_warning_is_given_once_when_the_node_stops_before_the_first_interval() {
    let given = AtomicUsize::new(0);
    let clock = a_clock();
    let stop = tokio::sync::Notify::new();
    let scenario = async {
        until_waiting_on(&clock).await;
        stop.notify_one();
    };

    tokio::join!(
        repeat(
            &clock,
            Duration::from_secs(10),
            || {
                let _given = given.fetch_add(1, Ordering::Relaxed);
            },
            stop.notified(),
        ),
        scenario
    );

    assert_eq!(given.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_repeated_warning_stops_with_the_node() {
    let given = AtomicUsize::new(0);

    repeat(
        &a_clock(),
        Duration::from_secs(10),
        || {
            let _given = given.fetch_add(1, Ordering::Relaxed);
        },
        std::future::ready(()),
    )
    .await;

    assert_eq!(
        given.load(Ordering::Relaxed),
        1,
        "the first warning is given before the first wait"
    );
}

fn latest_revisions() -> LatestRevisions {
    let config = ostrel_config::ClusterConfig::from_yaml(
        "cluster:\n  name: test-cluster\nbackend:\n  kind: memory\nlisteners:\n  - name: internal\n    kind: grpc\n    bind: 127.0.0.1:7700\n",
    )
    .expect("the fixture's config parses");
    let cel = ostrel_auth::cel::CelCompiler::new(
        ostrel_auth::cel::CelLimits::new(4096, 100_000, Duration::from_hours(1))
            .expect("the limits hold"),
    );
    LatestRevisions::new(Arc::new(ostrel_registry::ContractRules::new(
        ostrel_registry::op_policy::ClusterPolicy::from_config(&config)
            .expect("the default policy holds"),
        cel,
        config.listeners.clone(),
        config.quotas.clone(),
    )))
}

fn contracts_loaded(readiness: &Readiness) -> bool {
    !readiness
        .failing()
        .contains(&ReadinessCheck::ContractsLoaded)
}

#[tokio::test]
async fn a_node_is_not_ready_for_contracts_until_its_follower_has_taken_its_subscription() {
    let backend = FaultyBackend::new(MemoryBackend::new(Arc::new(SystemClock)));
    let hold = backend.faults().hold_calls();
    let readiness = Readiness::starting(Arc::new(a_clock()));
    let latest = latest_revisions();
    let following = follow_contracts(
        &latest,
        &backend,
        &SystemClock,
        Duration::from_hours(1),
        &readiness,
    );
    let watching = async {
        hold.until_calls(1).await;
        let while_held = contracts_loaded(&readiness);
        hold.release();
        for _ in 0..10_000 {
            if contracts_loaded(&readiness) {
                return (while_held, true);
            }
            tokio::task::yield_now().await;
        }
        (while_held, false)
    };

    let seen = tokio::select! {
        () = following => unreachable!("a follower does not end"),
        seen = watching => seen,
    };

    assert_eq!(
        seen,
        (false, true),
        "not ready while the subscription is held, ready once it is released and the first sync ran"
    );
}

#[test]
fn the_in_memory_backend_is_warned_about_every_ten_minutes() {
    assert_eq!(SINGLE_REPLICA_WARNING_INTERVAL, Duration::from_mins(10));
}

#[tokio::test(start_paused = true)]
async fn the_probe_loop_probes_at_once_and_then_when_the_clock_reaches_each_interval() {
    let clock = Arc::new(a_clock());
    let readiness = readiness_waiting_for_the_backend(&clock);
    let backend = MemoryBackend::new(Arc::new(SystemClock));
    let started = clock.now();
    let stop = tokio::sync::Notify::new();
    let scenario = async {
        until_waiting_on(&clock).await;
        let first = readiness.backend_answered_at();
        clock
            .advance(
                BACKEND_PROBE_INTERVAL
                    .checked_sub(A_MICROSECOND)
                    .expect("the interval is longer than a microsecond"),
            )
            .expect("the test clock stays in range");
        let short = (clock.sleepers(), readiness.backend_answered_at());
        clock
            .advance(A_MICROSECOND)
            .expect("the test clock stays in range");
        until_waiting_on(&clock).await;
        let second = readiness.backend_answered_at();
        stop.notify_one();
        (first, short, second)
    };

    let (first, short, second) = tokio::join!(
        probe_backend(&backend, &readiness, async { stop.notified().await }),
        scenario
    )
    .1;

    assert_eq!(first, Some(started), "probed at once");
    assert_eq!(
        short,
        (1, Some(started)),
        "a microsecond short of the interval the loop still sleeps and has not probed again"
    );
    assert_eq!(
        second,
        instant_after(started, BACKEND_PROBE_INTERVAL),
        "probed when the clock reached the interval"
    );
}
