use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use ostrel_backend::SystemClock;
use ostrel_backend::conformance::FaultyBackend;
use ostrel_backend_memory::MemoryBackend;

use super::*;
use crate::node::readiness::ReadinessCheck;

/// A node that met every condition of its startup but the one a probe of the Backend decides.
fn readiness_waiting_for_the_backend() -> Readiness {
    let readiness = Readiness::starting();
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
    let readiness = readiness_waiting_for_the_backend();
    let answered_at = Instant::now();

    let probed = probe_once(&backend, &readiness, answered_at).await;

    assert_eq!(probed.map_err(|error| error.to_string()), Ok(()));
    assert_eq!(readiness.failing(answered_at), Vec::new());
}

#[tokio::test]
async fn a_probe_the_backend_does_not_answer_leaves_the_node_unready_and_says_why() {
    let backend = FaultyBackend::new(MemoryBackend::new(Arc::new(SystemClock)));
    backend.faults().make_unavailable(1);
    let readiness = readiness_waiting_for_the_backend();
    let answered_at = Instant::now();

    let probed = probe_once(&backend, &readiness, answered_at).await;

    assert_eq!(
        probed.map_err(|error| error.to_string()),
        Err("backend operation not executed".to_owned())
    );
    assert_eq!(
        readiness.failing(answered_at),
        vec![ReadinessCheck::BackendReachable]
    );
}

#[tokio::test(start_paused = true)]
async fn a_repeated_warning_is_given_at_once_and_then_every_interval() {
    let given = AtomicUsize::new(0);
    let every = Duration::from_secs(10);
    let stop = tokio::time::sleep(every * 2 + Duration::from_secs(1));

    repeat(
        every,
        || {
            let _given = given.fetch_add(1, Ordering::Relaxed);
        },
        stop,
    )
    .await;

    assert_eq!(
        given.load(Ordering::Relaxed),
        3,
        "at once, after one interval and after the second"
    );
}

#[tokio::test(start_paused = true)]
async fn a_repeated_warning_is_given_once_when_the_node_stops_before_the_first_interval() {
    let given = AtomicUsize::new(0);
    let stop = tokio::time::sleep(Duration::from_secs(1));

    repeat(
        Duration::from_secs(10),
        || {
            let _given = given.fetch_add(1, Ordering::Relaxed);
        },
        stop,
    )
    .await;

    assert_eq!(given.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_repeated_warning_stops_with_the_node() {
    let given = AtomicUsize::new(0);

    repeat(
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
        .failing(Instant::now())
        .contains(&ReadinessCheck::ContractsLoaded)
}

#[tokio::test]
async fn a_node_is_not_ready_for_contracts_until_its_follower_has_taken_its_subscription() {
    let backend = FaultyBackend::new(MemoryBackend::new(Arc::new(SystemClock)));
    let hold = backend.faults().hold_calls();
    let readiness = Readiness::starting();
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
