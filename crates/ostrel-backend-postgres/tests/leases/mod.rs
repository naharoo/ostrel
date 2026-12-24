//! The expiry entries of the node leases, and the sweeps that delete what has lapsed, against a real server.

use std::num::NonZeroU32;
use std::time::Duration;

use crate::contention::{Rig, rig};
use crate::support::{administer, ask};
use ostrel_backend::types::{NodeInfo, Page, RegFilter, Registration, SessionId, SweepKind};
use ostrel_backend::{Backend, BoxError};
use ostrel_gateway_proto::identifiers::{OpId, RegId};
use ostrel_values::{NodeId, Ts};

const TTL: Duration = Duration::from_secs(15);
const START: i64 = 1_700_000_000_000_000;
const TTL_MICROS: i64 = 15_000_000;

fn node() -> Result<NodeInfo, BoxError> {
    Ok(NodeInfo {
        node_id: NodeId::generate(),
        version: "1.0.0".to_owned(),
        started_at: Ts::try_from(START)?,
        counts: None,
        lease_ends_at: None,
    })
}

fn registration(session: &str) -> Result<Registration, BoxError> {
    Ok(Registration {
        reg_id: RegId::generate(),
        client_id: "client-a".to_owned(),
        session_id: SessionId::try_from(session)?,
        node_id: NodeId::generate(),
        group: "default".parse()?,
        ops: vec!["acme.orders.v1.Orders/Create".parse::<OpId>()?],
        capacity: 1,
        labels: std::collections::BTreeMap::new(),
        lease_ttl: TTL,
        sdk: None,
    })
}

/// `due_at` and the hold of the `NodeLease` entry of `node`, as text, or `none` for no entry.
async fn entry(rig: &Rig, node: &NodeId) -> Result<String, BoxError> {
    ask(
        rig.running.admin_url(),
        &format!(
            "SELECT coalesce((SELECT due_at || '/' || coalesce(claim_id, '-') FROM \"{}\".expiry \
             WHERE kind = 'NodeLease' AND subject = '{node}'), 'none')",
            rig.schema
        ),
    )
    .await
}

async fn hold(rig: &Rig, node: &NodeId) -> Result<(), BoxError> {
    hold_until(rig, node, START + 60_000_000).await
}

async fn hold_until(rig: &Rig, node: &NodeId, held_until: i64) -> Result<(), BoxError> {
    administer(
        rig.running.admin_url(),
        &format!(
            "UPDATE \"{}\".expiry SET claim_id = 'claim-1', held_until = {held_until} WHERE subject = '{node}'",
            rig.schema
        ),
    )
    .await
}

#[tokio::test]
async fn a_heartbeat_makes_the_node_lease_entry_due_at_the_end_of_the_lease_and_a_renewal_moves_it_unheld()
 {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    let node = node().unwrap();

    rig.backend.node_heartbeat(&node, TTL).await.unwrap();
    assert_eq!(
        entry(&rig, &node.node_id).await.unwrap(),
        format!("{}/-", START + TTL_MICROS)
    );
    hold(&rig, &node.node_id).await.unwrap();
    assert_eq!(
        entry(&rig, &node.node_id).await.unwrap(),
        format!("{}/claim-1", START + TTL_MICROS)
    );
    rig.clock.advance(Duration::from_secs(5)).unwrap();
    rig.backend.node_heartbeat(&node, TTL).await.unwrap();

    assert_eq!(
        entry(&rig, &node.node_id).await.unwrap(),
        format!("{}/-", START + 5_000_000 + TTL_MICROS),
        "a renewal moves the entry and the claim that held it no longer does"
    );
}

#[tokio::test]
async fn a_node_that_leaves_makes_its_entry_due_now_and_frees_it_and_an_unknown_one_leaves_no_entry()
 {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    let leaving = node().unwrap();
    let unknown = node().unwrap();
    rig.backend.node_heartbeat(&leaving, TTL).await.unwrap();
    hold(&rig, &leaving.node_id).await.unwrap();
    rig.clock.advance(Duration::from_secs(2)).unwrap();

    rig.backend.node_leave(&leaving.node_id).await.unwrap();
    rig.backend.node_leave(&unknown.node_id).await.unwrap();

    assert_eq!(
        entry(&rig, &leaving.node_id).await.unwrap(),
        format!("{}/-", START + 2_000_000)
    );
    assert_eq!(entry(&rig, &unknown.node_id).await.unwrap(), "none");
    assert_eq!(rig.backend.nodes().await.unwrap(), Vec::new());
}

#[tokio::test]
async fn a_node_that_leaves_while_a_claim_holds_its_due_entry_makes_it_due_now_and_frees_it() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    let held = node().unwrap();
    rig.backend.node_heartbeat(&held, TTL).await.unwrap();
    hold(&rig, &held.node_id).await.unwrap();
    rig.clock.advance(TTL + Duration::from_secs(1)).unwrap();

    rig.backend.node_leave(&held.node_id).await.unwrap();

    assert_eq!(
        entry(&rig, &held.node_id).await.unwrap(),
        format!("{}/-", START + TTL_MICROS + 1_000_000),
        "a claim that holds an entry that came due hides it from the next claim; leaving makes it due again at \
         once, as the memory and Redis adapters do, so the reaper that comes next interrupts the node's streams"
    );
}

#[tokio::test]
async fn a_node_whose_due_entry_is_unheld_or_whose_hold_has_lapsed_keeps_both_when_it_leaves() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    let unheld = node().unwrap();
    let lapsed_hold = node().unwrap();
    rig.backend.node_heartbeat(&unheld, TTL).await.unwrap();
    rig.backend.node_heartbeat(&lapsed_hold, TTL).await.unwrap();
    hold_until(&rig, &lapsed_hold.node_id, START + TTL_MICROS + 500_000)
        .await
        .unwrap();
    rig.clock.advance(TTL + Duration::from_secs(1)).unwrap();

    rig.backend.node_leave(&unheld.node_id).await.unwrap();
    rig.backend.node_leave(&lapsed_hold.node_id).await.unwrap();

    assert_eq!(
        entry(&rig, &unheld.node_id).await.unwrap(),
        format!("{}/-", START + TTL_MICROS),
        "an entry that is due and held by nobody is already due now"
    );
    assert_eq!(
        entry(&rig, &lapsed_hold.node_id).await.unwrap(),
        format!("{}/claim-1", START + TTL_MICROS),
        "a hold that has lapsed hides nothing, so the entry is due already and the leave leaves it as it is"
    );
}

#[tokio::test]
async fn a_node_is_listed_until_its_lease_ends_and_absent_at_the_microsecond_it_does() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    let leasing = node().unwrap();
    rig.backend.node_heartbeat(&leasing, TTL).await.unwrap();
    let listed = |nodes: Vec<NodeInfo>| {
        nodes
            .into_iter()
            .map(|node| node.node_id)
            .collect::<Vec<_>>()
    };

    rig.clock
        .advance(TTL.checked_sub(Duration::from_micros(1)).unwrap())
        .unwrap();
    let one_microsecond_before = listed(rig.backend.nodes().await.unwrap());
    rig.clock.advance(Duration::from_micros(1)).unwrap();
    let at_the_end = listed(rig.backend.nodes().await.unwrap());

    assert_eq!(one_microsecond_before, vec![leasing.node_id]);
    assert_eq!(
        at_the_end,
        Vec::new(),
        "a node whose lease ends now is absent, without a sweep"
    );
}

#[tokio::test]
async fn a_sweep_of_nodes_deletes_the_lapsed_ones_up_to_its_batch_and_leaves_the_live_one() {
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    for _ in 0..3 {
        rig.backend
            .node_heartbeat(&node().unwrap(), TTL)
            .await
            .unwrap();
    }
    rig.clock.advance(Duration::from_secs(10)).unwrap();
    let live = node().unwrap();
    rig.backend.node_heartbeat(&live, TTL).await.unwrap();
    rig.clock.advance(Duration::from_secs(5)).unwrap();

    assert_eq!(rig.backend.sweep(SweepKind::Nodes, 2).await.unwrap(), 2);
    assert_eq!(rig.backend.sweep(SweepKind::Nodes, 2).await.unwrap(), 1);
    assert_eq!(rig.backend.sweep(SweepKind::Nodes, 2).await.unwrap(), 0);

    let kept: Vec<_> = rig
        .backend
        .nodes()
        .await
        .unwrap()
        .into_iter()
        .map(|node| node.node_id)
        .collect();
    assert_eq!(kept, vec![live.node_id]);
}

#[tokio::test]
async fn a_sweep_of_registrations_deletes_the_lapsed_ones_up_to_its_batch_and_leaves_the_live_one()
{
    let rig = rig(Duration::from_secs(30)).await.unwrap();
    for session in ["s1", "s2", "s3"] {
        rig.backend
            .register(registration(session).unwrap())
            .await
            .unwrap();
    }
    rig.clock.advance(Duration::from_secs(10)).unwrap();
    let live = registration("s4").unwrap();
    rig.backend.register(live.clone()).await.unwrap();
    rig.clock.advance(Duration::from_secs(5)).unwrap();

    assert_eq!(
        rig.backend
            .sweep(SweepKind::Registrations, 2)
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        rig.backend
            .sweep(SweepKind::Registrations, 2)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        rig.backend
            .sweep(SweepKind::Registrations, 2)
            .await
            .unwrap(),
        0
    );

    let kept = rig
        .backend
        .registrations(
            RegFilter::default(),
            Page {
                after: None,
                limit: NonZeroU32::new(10).unwrap(),
            },
        )
        .await
        .unwrap();
    let kept: Vec<_> = kept
        .items
        .iter()
        .map(|info| info.registration.reg_id)
        .collect();
    assert_eq!(kept, vec![live.reg_id]);
    assert_eq!(
        rig.count(&format!(
            "SELECT count(*) FROM \"{}\".registration_ops",
            rig.schema
        ))
        .await
        .unwrap(),
        1,
        "the op rows of the swept registrations went with them"
    );
}
