use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::ManualClock;
use ostrel_backend::types::{
    Channel, Event, ExpiryId, ExpiryKind, ExpirySubject, GroupInfo, Next, NodeCounts, NodeInfo,
    Registration, Resolve, ResolveReason, ResolveTarget, SessionId,
};
use ostrel_gateway_proto::identifiers::{OpId, RegId};
use ostrel_values::Ts;

use super::*;
use crate::test_backend::{FailingMethod, FakeBackend, FakeCall};
use crate::test_support::{
    CREATE, asking_node, backend_clock, group, local_clock, op, until_waiting_on,
};

/// A node that keeps its lease, with the Backend clock its lease is measured against.
struct Fixture {
    backend: FakeBackend,
    clock: Arc<ManualClock>,
    local: Arc<ManualClock>,
    node: NodeInfo,
}

fn fixture() -> Fixture {
    let clock = backend_clock();
    let node = NodeInfo {
        node_id: NodeId::generate(),
        version: "0.1.0".to_owned(),
        started_at: clock.now(),
        counts: None,
        lease_ends_at: None,
    };
    Fixture {
        backend: FakeBackend::new(Arc::clone(&clock)),
        clock,
        local: local_clock(),
        node,
    }
}

impl Fixture {
    fn lease(&self) -> NodeLease<'_> {
        NodeLease::new(&self.backend, &*self.local, self.node.clone())
    }

    fn node_id(&self) -> NodeId {
        self.node.node_id
    }

    /// The node's `NodeLease` entry and when it comes due, while the expiry index holds one.
    fn entry(&self) -> Option<(ExpiryId, Ts)> {
        self.backend
            .expiry_entry(ExpiryKind::NodeLease, &ExpirySubject::Node(self.node_id()))
    }

    /// A registration of a responder that was connected to this node.
    async fn register(&self, reg_id: RegId, op: &OpId) {
        self.backend
            .register(Registration {
                reg_id,
                client_id: "orders-app".to_owned(),
                session_id: SessionId::try_from("session-1").expect("the test session id is set"),
                node_id: self.node_id(),
                group: group(),
                ops: vec![op.clone()],
                capacity: 1,
                labels: BTreeMap::new(),
                lease_ttl: Duration::from_secs(30),
                sdk: None,
            })
            .await
            .expect("the test registration is accepted");
    }

    async fn live_nodes(&self) -> Vec<NodeInfo> {
        self.backend
            .nodes()
            .await
            .expect("the fake Backend lists its nodes")
    }

    fn advance(&self, by: Duration) {
        self.clock
            .advance(by)
            .expect("the test clock stays in range");
    }
}

/// How many heartbeats the fake received.
fn heartbeats(backend: &FakeBackend) -> usize {
    backend
        .take_calls()
        .iter()
        .filter(|call| matches!(call, FakeCall::NodeHeartbeat { .. }))
        .count()
}

#[tokio::test]
async fn a_renewed_lease_lasts_three_heartbeats() {
    let fixture = fixture();

    fixture
        .lease()
        .renew()
        .await
        .expect("the fake Backend takes the heartbeat");

    assert_eq!(
        LEASE_TTL,
        HEARTBEAT_INTERVAL * 3,
        "two heartbeats may be lost before the cluster gives a node up"
    );
    assert_eq!(
        fixture.backend.take_calls(),
        vec![FakeCall::NodeHeartbeat {
            node: fixture.node.clone(),
            ttl: LEASE_TTL,
        }]
    );
    assert_eq!(fixture.live_nodes().await, vec![fixture.node.clone()]);
}

#[tokio::test]
async fn a_renewed_lease_comes_due_a_lease_ttl_later() {
    let fixture = fixture();
    let renewed_at = fixture.clock.now();

    fixture
        .lease()
        .renew()
        .await
        .expect("the fake Backend takes the heartbeat");

    let (_, due_at) = fixture
        .entry()
        .expect("a node that heartbeated has a lease");
    assert_eq!(
        due_at.unix_micros(),
        renewed_at.unix_micros() + i64::try_from(LEASE_TTL.as_micros()).expect("the ttl fits"),
    );
}

#[tokio::test]
async fn a_lease_nobody_renews_leaves_its_node_out_of_the_cluster() {
    let fixture = fixture();
    fixture
        .lease()
        .renew()
        .await
        .expect("the fake Backend takes the heartbeat");

    fixture.advance(LEASE_TTL);

    assert_eq!(
        fixture.live_nodes().await,
        Vec::new(),
        "a record whose lease has run out reads as absent"
    );
    assert!(
        fixture.entry().is_some(),
        "the lease is still there to be claimed, which is what makes the expiry cause an action"
    );
}

#[tokio::test]
async fn a_node_that_leaves_gives_its_lease_up_at_once() {
    let fixture = fixture();
    fixture
        .lease()
        .renew()
        .await
        .expect("the fake Backend takes the heartbeat");
    fixture.backend.take_calls();

    fixture
        .lease()
        .leave()
        .await
        .expect("the fake Backend takes the departure");

    assert_eq!(
        fixture.backend.take_calls(),
        vec![FakeCall::NodeLeave {
            node_id: fixture.node_id(),
        }]
    );
    assert_eq!(fixture.live_nodes().await, Vec::new());
    let (_, due_at) = fixture.entry().expect("the lease is still claimable");
    assert_eq!(
        due_at,
        fixture.clock.now(),
        "the cluster never waits out the lease of a node that drained"
    );
}

#[tokio::test]
async fn a_lease_the_backend_would_not_renew_is_reported() {
    let fixture = fixture();
    fixture.backend.fail(FailingMethod::NodeHeartbeat, 1);

    let failed = fixture.lease().renew().await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
}

const A_MICROSECOND: Duration = Duration::from_micros(1);

#[tokio::test(start_paused = true)]
async fn a_held_lease_is_renewed_when_the_clock_reaches_each_heartbeat() {
    let fixture = fixture();
    let lease = fixture.lease();
    let stop = tokio::sync::Notify::new();
    let scenario = async {
        until_waiting_on(&fixture.local, "the heartbeat").await;
        let mut seen = vec![heartbeats(&fixture.backend)];
        fixture
            .local
            .advance(
                HEARTBEAT_INTERVAL
                    .checked_sub(A_MICROSECOND)
                    .expect("the interval is longer"),
            )
            .expect("in range");
        seen.push(heartbeats(&fixture.backend));
        assert_eq!(
            fixture.local.sleepers(),
            1,
            "the heartbeat is still waiting, unwoken"
        );
        fixture.local.advance(A_MICROSECOND).expect("in range");
        until_waiting_on(&fixture.local, "the heartbeat after its renewal").await;
        seen.push(heartbeats(&fixture.backend));
        fixture
            .local
            .advance(
                HEARTBEAT_INTERVAL
                    .checked_sub(A_MICROSECOND)
                    .expect("the interval is longer"),
            )
            .expect("in range");
        seen.push(heartbeats(&fixture.backend));
        fixture.local.advance(A_MICROSECOND).expect("in range");
        until_waiting_on(&fixture.local, "the heartbeat after its second renewal").await;
        seen.push(heartbeats(&fixture.backend));
        stop.notify_one();
        seen
    };

    let ((), seen) = tokio::join!(lease.hold(stop.notified()), scenario);

    assert_eq!(
        seen,
        vec![1, 0, 1, 0, 1],
        "one at once, none a microsecond short of the interval, one at it, and so again"
    );
}

#[tokio::test(start_paused = true)]
async fn a_renewal_the_backend_refused_does_not_stop_the_heartbeat() {
    let fixture = fixture();
    fixture.backend.fail(FailingMethod::NodeHeartbeat, 1);
    let lease = fixture.lease();
    let stop = tokio::sync::Notify::new();
    let scenario = async {
        until_waiting_on(&fixture.local, "the heartbeat").await;
        fixture.local.advance(HEARTBEAT_INTERVAL).expect("in range");
        until_waiting_on(&fixture.local, "the heartbeat after its renewal").await;
        stop.notify_one();
    };

    tokio::join!(lease.hold(stop.notified()), scenario);

    assert_eq!(heartbeats(&fixture.backend), 2);
    assert_eq!(
        fixture.live_nodes().await,
        vec![fixture.node.clone()],
        "the lease outlives two missed heartbeats, so the next renewal is in time"
    );
}

#[tokio::test(start_paused = true)]
async fn a_stop_while_the_heartbeat_waits_ends_it_without_another_renewal() {
    let fixture = fixture();
    let lease = fixture.lease();
    let stop = tokio::sync::Notify::new();
    let scenario = async {
        until_waiting_on(&fixture.local, "the heartbeat").await;
        stop.notify_one();
    };

    tokio::join!(lease.hold(stop.notified()), scenario);

    assert_eq!(
        heartbeats(&fixture.backend),
        1,
        "only the renewal at the start"
    );
}

#[tokio::test]
async fn the_lease_of_a_node_that_stopped_heartbeating_is_acknowledged() {
    let fixture = fixture();
    fixture
        .lease()
        .renew()
        .await
        .expect("the fake Backend takes the heartbeat");
    fixture.advance(LEASE_TTL);
    let (entry, _) = fixture.entry().expect("the lease is claimable");
    let claim = fixture.backend.claimed_by_a_reaper(
        ExpiryKind::NodeLease,
        &ExpirySubject::Node(fixture.node_id()),
    );
    fixture.backend.take_calls();

    node_lost(&fixture.backend, &entry, &claim, fixture.node_id())
        .await
        .expect("the lease of a lost node is handled");

    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::StreamingCallsOf {
                node_id: fixture.node_id()
            },
            FakeCall::AckExpired {
                kind: ExpiryKind::NodeLease,
                ids: vec![entry],
            },
        ],
        "the streams of the node are listed, none is held, and the node's own record is swept"
    );
    assert_eq!(fixture.entry(), None);
}

#[tokio::test]
async fn the_registrations_of_a_lost_node_are_left_to_their_own_leases() {
    let fixture = fixture();
    let reg_id = RegId::generate();
    fixture.register(reg_id, &op(CREATE)).await;
    fixture
        .lease()
        .renew()
        .await
        .expect("the fake Backend takes the heartbeat");
    fixture.advance(LEASE_TTL);
    let (entry, _) = fixture.entry().expect("the lease is claimable");

    node_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        fixture.node_id(),
    )
    .await
    .expect("the lease of a lost node is handled");

    assert!(
        fixture.backend.registration(&reg_id).is_some(),
        "a responder of the dead node may have reconnected elsewhere already"
    );
    assert_eq!(
        fixture
            .backend
            .members(&op(CREATE), &asking_node())
            .await
            .expect("the fake Backend answers the membership"),
        vec![GroupInfo {
            group: group(),
            live_registrations: 1,
            advertised_credits: 1,
            running_attempts: 0,
            local_registrations: 0,
            local_credits: 0,
        }]
    );
    assert_eq!(
        fixture.backend.published(),
        Vec::<(Channel, Event)>::new(),
        "a lost node changed no op's membership, so there is nothing to announce"
    );
}

#[tokio::test]
async fn a_lease_the_backend_would_not_acknowledge_is_reported() {
    let fixture = fixture();
    let entry = ExpiryId::try_from("n_gone").expect("the test entry id is not empty");
    fixture.backend.fail(FailingMethod::AckExpired, 1);

    let failed = node_lost(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        fixture.node_id(),
    )
    .await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
}

#[tokio::test]
async fn the_streams_of_a_lost_node_are_interrupted_before_its_lease_is_acknowledged() {
    let streaming = crate::test_support::CallFixture::running_stream(
        crate::test_support::CallSettings::default(),
    )
    .await;
    let entry = ExpiryId::try_from("n_gone").expect("the test entry id is not empty");
    streaming.backend.take_calls();

    node_lost(
        &streaming.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        streaming.node_id,
    )
    .await
    .expect("the lease of a lost node is handled");

    assert_eq!(
        streaming.backend.take_calls(),
        vec![
            FakeCall::StreamingCallsOf {
                node_id: streaming.node_id
            },
            FakeCall::Resolve(Resolve {
                reason: ResolveReason::StreamInterrupted { detail_code: None },
                target: ResolveTarget::Call(streaming.call_id),
                next: Next::Final,
            }),
            FakeCall::AckExpired {
                kind: ExpiryKind::NodeLease,
                ids: vec![entry],
            },
        ]
    );
}

#[tokio::test]
async fn a_lease_whose_streams_could_not_all_be_interrupted_is_not_acknowledged() {
    let streaming = crate::test_support::CallFixture::running_stream(
        crate::test_support::CallSettings::default(),
    )
    .await;
    let entry = ExpiryId::try_from("n_gone").expect("the test entry id is not empty");
    streaming
        .backend
        .script_resolves([crate::test_backend::TransitionReply::NotExecuted]);
    streaming.backend.take_calls();

    let failed = node_lost(
        &streaming.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        streaming.node_id,
    )
    .await;

    assert!(
        matches!(failed, Err(BackendError::NotExecuted { .. })),
        "{failed:?}"
    );
    assert_eq!(
        streaming.backend.take_calls().len(),
        2,
        "the listing and the failed resolve, and no acknowledgement"
    );
}

#[tokio::test]
async fn a_renewal_publishes_whether_the_node_drains_at_that_renewal() {
    let fixture = fixture();
    let draining = std::sync::atomic::AtomicBool::new(false);
    let counts = || NodeCounts {
        connections: 0,
        sessions: 0,
        draining: draining.load(std::sync::atomic::Ordering::SeqCst),
    };
    let lease = fixture.lease().with_counts(&counts);

    lease.renew().await.expect("the lease is renewed");
    let before = fixture.live_nodes().await;
    draining.store(true, std::sync::atomic::Ordering::SeqCst);
    lease.renew().await.expect("the lease is renewed");
    let after = fixture.live_nodes().await;

    let flags = |nodes: &[NodeInfo]| {
        nodes
            .iter()
            .map(|node| node.counts.map(|counts| counts.draining))
            .collect::<Vec<_>>()
    };
    assert_eq!(flags(&before), vec![Some(false)]);
    assert_eq!(flags(&after), vec![Some(true)]);
}

#[tokio::test]
async fn a_renewal_publishes_the_counts_the_node_has_at_that_renewal() {
    let fixture = fixture();
    let connections = std::sync::atomic::AtomicU64::new(3);
    let counts = || NodeCounts {
        connections: connections.load(std::sync::atomic::Ordering::SeqCst),
        sessions: 0,
        draining: false,
    };
    let lease = fixture.lease().with_counts(&counts);

    lease.renew().await.expect("the lease is renewed");
    let first = fixture.live_nodes().await;
    connections.store(9, std::sync::atomic::Ordering::SeqCst);
    lease.renew().await.expect("the lease is renewed");
    let second = fixture.live_nodes().await;

    assert_eq!(
        first.iter().map(|node| node.counts).collect::<Vec<_>>(),
        vec![Some(NodeCounts {
            connections: 3,
            sessions: 0,
            draining: false,
        })]
    );
    assert_eq!(
        second.iter().map(|node| node.counts).collect::<Vec<_>>(),
        vec![Some(NodeCounts {
            connections: 9,
            sessions: 0,
            draining: false,
        })]
    );
}

#[tokio::test]
async fn a_lease_that_has_no_source_of_counts_publishes_none() {
    let fixture = fixture();

    fixture.lease().renew().await.expect("the lease is renewed");

    assert_eq!(
        fixture
            .live_nodes()
            .await
            .iter()
            .map(|node| node.counts)
            .collect::<Vec<_>>(),
        vec![None]
    );
}
