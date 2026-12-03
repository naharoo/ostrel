use std::time::Duration;

use ostrel_proto::identifiers::NodeId;

use super::samples::{group, node, op, registration, session};
use super::{BackendFactory, ConformanceError, ConformanceFixture};
use crate::types::{Expired, ExpiryKind, ExpirySubject, NodeInfo, Registration};
use crate::{Backend, BackendError};

const NODE_TTL: Duration = Duration::from_secs(15);
const CLAIM_TTL: Duration = Duration::from_secs(30);

fn by_node_id(mut nodes: Vec<NodeInfo>) -> Vec<NodeInfo> {
    nodes.sort_by_key(|info| info.node_id);
    nodes
}

fn subjects(claimed: &[Expired]) -> Vec<(ExpiryKind, ExpirySubject)> {
    claimed
        .iter()
        .map(|expired| (expired.kind(), expired.subject().clone()))
        .collect()
}

pub async fn f9_node_heartbeat_keeps_a_node_listed_until_its_node_lease_expires<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let first = node("1.0.0");
    let second = node("1.0.0");
    backend.node_heartbeat(&first, NODE_TTL).await?;
    backend.node_heartbeat(&second, NODE_TTL).await?;

    assert_eq!(
        backend.nodes().await?,
        by_node_id(vec![first.clone(), second.clone()]),
        "every node that heartbeats is listed"
    );

    fixture.clock().advance(Duration::from_secs(10))?;
    let upgraded = NodeInfo {
        version: "1.1.0".to_owned(),
        ..first
    };
    backend.node_heartbeat(&upgraded, NODE_TTL).await?;

    assert_eq!(
        backend.nodes().await?,
        by_node_id(vec![upgraded.clone(), second.clone()]),
        "a heartbeat replaces the node's record"
    );
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ExpiryKind::NodeLease, 10, CLAIM_TTL)
                .await?
        ),
        Vec::new(),
        "no node lease is due before its ttl passes"
    );

    fixture.clock().advance(Duration::from_secs(5))?;

    assert_eq!(
        backend.nodes().await?,
        vec![upgraded],
        "a node whose lease ends now is absent, without a sweep"
    );
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ExpiryKind::NodeLease, 10, CLAIM_TTL)
                .await?
        ),
        vec![(ExpiryKind::NodeLease, ExpirySubject::Node(second.node_id))],
        "the expired node's NodeLease entry is due; the renewed node's is not"
    );
    Ok(())
}

pub async fn f108_node_leave_removes_the_node_and_makes_its_node_lease_due_now<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let leaving = node("1.0.0");
    let staying = node("1.0.0");
    backend.node_heartbeat(&leaving, NODE_TTL).await?;
    backend.node_heartbeat(&staying, NODE_TTL).await?;

    backend.node_leave(&leaving.node_id).await?;
    backend.node_leave(&NodeId::generate()).await?;

    assert_eq!(
        backend.nodes().await?,
        vec![staying],
        "a node that left is not listed"
    );
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ExpiryKind::NodeLease, 10, CLAIM_TTL)
                .await?
        ),
        vec![(ExpiryKind::NodeLease, ExpirySubject::Node(leaving.node_id))],
        "the leaving node's NodeLease entry is due at once, so its streams are interrupted without waiting \
         for its ttl; an unknown node leaving adds no entry"
    );
    Ok(())
}

pub async fn f109_leases_a_backend_cannot_represent_are_rejected<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let info = node("1.0.0");
    let create = op("acme.orders.v1.Orders/Create");
    let template = registration(
        &session("s1"),
        info.node_id,
        &group("default"),
        std::slice::from_ref(&create),
    );
    let unrepresentable = [Duration::ZERO, Duration::from_nanos(1_500), Duration::MAX];

    for ttl in unrepresentable {
        let heartbeat = backend.node_heartbeat(&info, ttl).await;
        let register = backend
            .register(Registration {
                lease_ttl: ttl,
                ..template.clone()
            })
            .await;

        assert!(
            matches!(heartbeat, Err(BackendError::Invalid { .. })),
            "a node ttl of {ttl:?} is invalid: {heartbeat:?}"
        );
        assert!(
            matches!(register, Err(BackendError::Invalid { .. })),
            "a lease ttl of {ttl:?} is invalid: {register:?}"
        );
    }
    assert_eq!(
        backend.nodes().await?,
        Vec::new(),
        "a rejected heartbeat stores no node"
    );
    assert_eq!(
        backend.members(&create).await?,
        Vec::new(),
        "a rejected registration stores nothing"
    );
    Ok(())
}
