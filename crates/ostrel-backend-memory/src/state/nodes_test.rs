use super::*;

fn ts(unix_micros: i64) -> Ts {
    Ts::try_from(unix_micros).unwrap()
}

fn node(version: &str) -> NodeInfo {
    NodeInfo {
        node_id: NodeId::generate(),
        version: version.to_owned(),
        started_at: ts(1),
    }
}

#[test]
fn a_node_is_live_until_just_before_its_lease_ends() {
    let mut nodes = NodesState::default();
    let info = node("1.0.0");

    nodes.heartbeat(info.clone(), ts(10));

    assert_eq!(nodes.live(ts(9)), vec![info]);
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

    assert_eq!(nodes.live(ts(15)), vec![upgraded]);
}

#[test]
fn live_nodes_are_listed_by_node_id() {
    let mut nodes = NodesState::default();
    let first = node("1.0.0");
    let second = node("1.0.0");
    nodes.heartbeat(second.clone(), ts(10));
    nodes.heartbeat(first.clone(), ts(10));

    let mut expected = vec![first, second];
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
