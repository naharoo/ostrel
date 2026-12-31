use std::sync::Arc;

use ostrel_backend::conformance::FaultyBackend;
use ostrel_backend::{
    Clock, ManualClock, ShardCount, ShardIndex, ShardedBackend, SlotMap, SystemClock,
};
use ostrel_backend_memory::MemoryBackend;
use ostrel_core::metrics::{BuildInfo, Metrics};
use ostrel_values::{NodeId, Ts};

use super::*;
use crate::node::readiness::{Readiness, ReadinessCheck};
use crate::node::shard_metered::ShardMetered;

type Shard = FaultyBackend<MemoryBackend>;

fn view_of(count: u16) -> (ShardView<Shard>, ShardedBackend<Shard>) {
    let map = SlotMap::new(ShardCount::new(count).unwrap());
    let shards = (0..count)
        .map(|_| FaultyBackend::new(MemoryBackend::new(Arc::new(SystemClock))))
        .collect();
    let router = ShardedBackend::new(map, shards).unwrap();
    let endpoints = (0..count).map(|n| format!("redis-{n}:6379")).collect();
    (ShardView::new(router.clone(), endpoints).unwrap(), router)
}

fn down(router: &ShardedBackend<Shard>, shard: u16) {
    router
        .shard(ShardIndex::new(shard))
        .unwrap()
        .faults()
        .make_unavailable(1);
}

fn metrics() -> (Arc<Metrics>, NodeId) {
    let node = NodeId::generate();
    let metrics = Metrics::new(
        node,
        true,
        &BuildInfo {
            version: "test",
            protocol: "test",
        },
    );
    (Arc::new(metrics), node)
}

fn readiness_waiting_for_the_backend() -> (Readiness, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock::new(
        Ts::try_from(1_800_000_000_000_000).expect("an instant"),
    ));
    let readiness = Readiness::starting(Arc::clone(&clock) as Arc<dyn Clock>);
    for check in ReadinessCheck::ALL {
        if check != ReadinessCheck::BackendReachable {
            readiness.satisfy(check);
        }
    }
    (readiness, clock)
}

fn gauge(metrics: &Metrics, node: NodeId, shard: &str) -> Option<String> {
    let wanted = format!("ostrel_backend_shard_up{{node=\"{node}\",shard=\"{shard}\"}} ");
    metrics
        .render()
        .lines()
        .find_map(|line| line.strip_prefix(&wanted).map(str::to_owned))
}

#[test]
fn the_endpoints_must_be_one_per_shard() {
    let (_view, router) = view_of(2);

    let refused = ShardView::new(router, vec!["redis-0:6379".to_owned()])
        .err()
        .expect("one endpoint cannot name two shards");

    assert_eq!(
        refused,
        ShardViewError::Endpoints {
            shards: 2,
            endpoints: 1
        }
    );
}

#[tokio::test]
async fn each_shard_is_listed_with_its_endpoint_and_its_slots_in_the_order_of_the_shards() {
    let (view, _router) = view_of(2);
    let (metrics, _node) = metrics();
    view.probe(&metrics).await;

    let listed = view.listing();

    let shown: Vec<_> = listed
        .iter()
        .map(|shard| {
            (
                shard.shard,
                shard.endpoint.as_str(),
                shard.first_slot,
                shard.last_slot,
                shard.reachable,
            )
        })
        .collect();
    assert_eq!(
        shown,
        vec![
            (0, "redis-0:6379", 0, 511, true),
            (1, "redis-1:6379", 512, 1023, true)
        ]
    );
}

#[tokio::test]
async fn a_shard_that_did_not_answer_is_unreachable_and_the_other_still_is_not() {
    let (view, router) = view_of(2);
    let (metrics, node) = metrics();
    down(&router, 1);

    let answered = view.probe(&metrics).await;

    assert!(answered, "one shard answered");
    let health: Vec<_> = view.listing().iter().map(|shard| shard.reachable).collect();
    assert_eq!(health, vec![true, false]);
    assert_eq!(gauge(&metrics, node, "0").as_deref(), Some("1"));
    assert_eq!(gauge(&metrics, node, "1").as_deref(), Some("0"));
}

#[tokio::test]
async fn a_shard_that_answers_again_is_reachable_again() {
    let (view, router) = view_of(2);
    let (metrics, _node) = metrics();
    down(&router, 0);
    view.probe(&metrics).await;

    view.probe(&metrics).await;

    let health: Vec<_> = view.listing().iter().map(|shard| shard.reachable).collect();
    assert_eq!(health, vec![true, true]);
}

#[tokio::test]
async fn no_shard_answering_is_no_answer() {
    let (view, router) = view_of(2);
    let (metrics, _node) = metrics();
    down(&router, 0);
    down(&router, 1);

    assert!(!view.probe(&metrics).await);
}

#[tokio::test]
async fn the_requests_of_a_probe_are_counted_once_under_the_shard_that_answered_them() {
    let (metrics, node) = metrics();
    let shards = (0..2)
        .map(|index| {
            ShardMetered::new(
                FaultyBackend::new(MemoryBackend::new(Arc::new(SystemClock))),
                index,
                Some(Arc::clone(&metrics)),
            )
        })
        .collect();
    let router = ShardedBackend::new(SlotMap::new(ShardCount::new(2).unwrap()), shards).unwrap();
    let view = ShardView::new(
        router.clone(),
        vec!["redis-0:6379".to_owned(), "redis-1:6379".to_owned()],
    )
    .unwrap();
    router
        .shard(ShardIndex::new(1))
        .unwrap()
        .inner()
        .faults()
        .make_unavailable(1);

    view.probe(&metrics).await;

    let text = metrics.render();
    for shard in ["0", "1"] {
        let wanted = format!(
            "ostrel_backend_requests_seconds_count{{node=\"{node}\",shard=\"{shard}\",method=\"now\"}} 1\n"
        );
        assert!(text.contains(&wanted), "{shard}: {text}");
    }
    assert!(text.contains(&format!(
        "ostrel_backend_errors_total{{node=\"{node}\",shard=\"1\",method=\"now\",kind=\"not_executed\"}} 1\n"
    )));
}

#[tokio::test]
async fn the_home_shard_answering_keeps_the_node_ready_and_none_answering_does_not() {
    let (view, router) = view_of(2);
    let (metrics, _node) = metrics();
    let (readiness, _clock) = readiness_waiting_for_the_backend();

    down(&router, 1);
    let one_answered = probe_shards_once(&view, &metrics, &readiness).await;
    let failing_after_one = readiness.failing();

    let (readiness, _clock) = readiness_waiting_for_the_backend();
    down(&router, 0);
    down(&router, 1);
    let none_answered = probe_shards_once(&view, &metrics, &readiness).await;

    assert!(one_answered.is_ok());
    assert_eq!(failing_after_one, Vec::new());
    assert!(none_answered.is_err());
    assert_eq!(readiness.failing(), vec![ReadinessCheck::BackendReachable]);
}

#[tokio::test]
async fn the_home_shard_not_answering_leaves_the_node_unready_though_another_shard_answers() {
    let (view, router) = view_of(2);
    let (metrics, _node) = metrics();
    let (readiness, _clock) = readiness_waiting_for_the_backend();
    down(&router, 0);

    let result = probe_shards_once(&view, &metrics, &readiness).await;

    assert!(result.is_err());
    assert_eq!(readiness.failing(), vec![ReadinessCheck::BackendReachable]);
    let health: Vec<_> = view.listing().iter().map(|shard| shard.reachable).collect();
    assert_eq!(health, vec![false, true]);
}

#[tokio::test]
async fn a_shard_other_than_the_home_shard_not_answering_keeps_the_node_ready() {
    let (view, router) = view_of(2);
    let (metrics, _node) = metrics();
    let (readiness, _clock) = readiness_waiting_for_the_backend();
    down(&router, 1);

    let result = probe_shards_once(&view, &metrics, &readiness).await;

    assert!(result.is_ok());
    assert_eq!(readiness.failing(), Vec::new());
}

#[tokio::test]
async fn what_the_router_reclaimed_is_counted_once_however_often_it_is_published() {
    let (view, _router) = view_of(2);
    let (metrics, node) = metrics();
    let counted = || {
        metrics
            .render()
            .lines()
            .find_map(|line| {
                line.strip_prefix(&format!(
                    "ostrel_quota_reservations_reclaimed_total{{node=\"{node}\"}} "
                ))
                .map(str::to_owned)
            })
            .unwrap_or_default()
    };

    view.publish_reclaimed(&metrics);
    view.publish_reclaimed(&metrics);

    assert_eq!(counted(), "0");
}

const GRACE: std::time::Duration = std::time::Duration::from_secs(30);

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_shard_is_asked_before_any_answer_is_waited_for() {
    let (view, router) = view_of(3);
    let (metrics, _node) = metrics();
    let holds: Vec<_> = (0..3)
        .map(|shard| {
            router
                .shard(ShardIndex::new(shard))
                .unwrap()
                .faults()
                .hold_calls()
        })
        .collect();

    let probing = view.probe(&metrics);
    let arrivals = async {
        for hold in &holds {
            hold.until_calls(1).await;
        }
    };
    let arrived = tokio::select! {
        () = arrivals => true,
        _gave_up = tokio::time::sleep(GRACE) => false,
        _answered = probing => false,
    };
    assert!(
        arrived,
        "the shards that reached their gate: {:?}",
        holds.iter().map(|hold| hold.calls()).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn exactly_the_home_shard_of_the_slot_map_is_marked_home() {
    let (view, router) = view_of(3);
    let (metrics, _node) = metrics();
    view.probe(&metrics).await;

    let home: Vec<_> = view.listing().iter().map(|shard| shard.home).collect();

    let expected: Vec<_> = (0..3)
        .map(|index| ShardIndex::new(index) == router.map().home_shard())
        .collect();
    assert_eq!(expected.iter().filter(|home| **home).count(), 1);
    assert_eq!(home, expected);
}
