use std::collections::BTreeMap;

use ostrel_backend::types::{ClusterCounts, QueueGroup};
use ostrel_gateway_proto::identifiers::{GroupName, OpId};

use super::*;
use crate::test_backend::{FailingMethod, FakeBackend};
use crate::test_support::backend_clock;

const CREATE: &str = "acme.orders.v1.Orders/Create";

fn op() -> OpId {
    CREATE.parse().unwrap()
}

fn group(name: &str) -> GroupName {
    name.parse().unwrap()
}

fn counts() -> ClusterCounts {
    ClusterCounts {
        calls_in_flight: BTreeMap::from([(op(), 4)]),
        queue_depth: BTreeMap::from([
            ((op(), QueueGroup::Group(group("blue"))), 2),
            ((op(), QueueGroup::Unassigned), 1),
        ]),
        registrations: BTreeMap::from([((op(), group("blue")), 3)]),
        free_credits: BTreeMap::from([((op(), group("blue")), 0)]),
    }
}

#[tokio::test]
async fn the_counts_are_what_the_backend_holds_with_the_instant_it_gives() {
    let backend = FakeBackend::new(backend_clock());
    backend.set_cluster_counts(counts());

    let live = live_counts(&backend).await.unwrap();

    assert_eq!(live.counts, counts());
    assert_eq!(live.sampled_at, backend.now().await.unwrap());
}

#[tokio::test]
async fn a_backend_with_nothing_in_it_has_empty_counts() {
    let backend = FakeBackend::new(backend_clock());

    let live = live_counts(&backend).await.unwrap();

    assert_eq!(live.counts, ClusterCounts::default());
}

#[tokio::test]
async fn a_backend_that_cannot_count_fails_the_read() {
    let backend = FakeBackend::new(backend_clock());
    backend.fail(FailingMethod::ClusterCounts, 1);

    assert!(live_counts(&backend).await.is_err());
}

#[tokio::test]
async fn a_backend_that_cannot_tell_the_time_fails_the_read() {
    let backend = FakeBackend::new(backend_clock());
    backend.fail(FailingMethod::Now, 1);

    assert!(live_counts(&backend).await.is_err());
}
