use std::num::NonZeroU32;

use super::*;

fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

fn node(version: &str) -> NodeInfo {
    NodeInfo {
        node_id: NodeId::generate(),
        version: version.to_owned(),
        started_at: ts(1),
        counts: None,
        lease_ends_at: None,
    }
}

/// What `live` answers of `info` whose lease ends at `ends` microseconds.
fn ending(info: &NodeInfo, ends: i64) -> NodeInfo {
    NodeInfo {
        lease_ends_at: Some(ts(ends)),
        ..info.clone()
    }
}

#[test]
fn a_node_is_live_until_just_before_its_lease_ends() {
    let mut nodes = NodesState::default();
    let info = node("1.0.0");

    nodes.heartbeat(info.clone(), ts(10));

    assert_eq!(nodes.live(ts(9)), vec![ending(&info, 10)]);
    assert_eq!(nodes.live(ts(10)), Vec::new());
}

#[test]
fn a_heartbeat_replaces_the_record_and_the_lease() {
    let mut nodes = NodesState::default();
    let info = node("1.0.0");
    nodes.heartbeat(info.clone(), ts(10));
    let upgraded = NodeInfo {
        version: "1.1.0".to_owned(),
        ..info
    };

    nodes.heartbeat(upgraded.clone(), ts(20));

    assert_eq!(nodes.live(ts(15)), vec![ending(&upgraded, 20)]);
}

#[test]
fn live_nodes_are_listed_by_node_id() {
    let mut nodes = NodesState::default();
    let first = node("1.0.0");
    let second = node("1.0.0");
    nodes.heartbeat(second.clone(), ts(10));
    nodes.heartbeat(first.clone(), ts(10));

    let mut expected = vec![ending(&first, 10), ending(&second, 10)];
    expected.sort_by_key(|info| info.node_id);
    assert_eq!(nodes.live(ts(1)), expected);
}

#[test]
fn a_node_that_left_is_not_live() {
    let mut nodes = NodesState::default();
    let info = node("1.0.0");
    nodes.heartbeat(info.clone(), ts(10));

    nodes.leave(&info.node_id);
    nodes.leave(&NodeId::generate());

    assert_eq!(nodes.live(ts(1)), Vec::new());
}

fn batch(size: u32) -> NonZeroU32 {
    NonZeroU32::new(size).unwrap()
}

#[test]
fn a_sweep_removes_the_nodes_whose_lease_ended_and_counts_them() {
    let mut nodes = NodesState::default();
    let ended = node("1.0.0");
    let ends_now = node("1.0.0");
    let live = node("1.0.0");
    nodes.heartbeat(ended, ts(5));
    nodes.heartbeat(ends_now, ts(10));
    nodes.heartbeat(live.clone(), ts(11));

    assert_eq!(nodes.sweep(ts(10), batch(10)), 2);
    assert_eq!(nodes.nodes.len(), 1);
    assert_eq!(nodes.live(ts(10)), vec![ending(&live, 11)]);
}

#[test]
fn a_sweep_removes_at_most_its_batch() {
    let mut nodes = NodesState::default();
    nodes.heartbeat(node("1.0.0"), ts(5));
    nodes.heartbeat(node("1.0.0"), ts(5));

    assert_eq!(nodes.sweep(ts(10), batch(1)), 1);
    assert_eq!(nodes.sweep(ts(10), batch(1)), 1);
    assert_eq!(nodes.sweep(ts(10), batch(1)), 0);
}
