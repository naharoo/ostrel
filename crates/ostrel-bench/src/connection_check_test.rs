use super::{Tally, cross_check, open_connections};

fn tally(node: &str, held: u64, reported: u64) -> Tally {
    Tally {
        node: node.to_owned(),
        held,
        reported,
    }
}

#[test]
fn the_connections_of_a_listener_are_read_from_the_gauge() {
    let text =
        "ostrel_connections{listener=\"grpc\"} 20003\nostrel_connections{listener=\"ops\"} 4\n";
    assert_eq!(open_connections(text, "grpc"), Some(20_003));
    assert_eq!(open_connections(text, "ops"), Some(4));
}

#[test]
fn a_listener_the_gauge_does_not_name_has_no_count() {
    assert_eq!(
        open_connections("ostrel_connections{listener=\"grpc\"} 3\n", "http"),
        None
    );
    assert_eq!(open_connections("", "grpc"), None);
}

#[test]
fn counts_that_agree_on_every_node_are_reported_as_agreeing() {
    let report = cross_check(&[
        tally("a", 100, 100),
        tally("b", 100, 100),
        tally("c", 100, 100),
    ]);
    assert!(report.agrees);
    assert_eq!(
        report.lines,
        [
            "connections cross-check, node a: held 100, /metrics 100: agree",
            "connections cross-check, node b: held 100, /metrics 100: agree",
            "connections cross-check, node c: held 100, /metrics 100: agree",
            "connections cross-check over 3 nodes: held 300, /metrics 300: agree",
        ]
    );
}

#[test]
fn a_node_that_counts_fewer_is_reported_with_the_difference() {
    let report = cross_check(&[tally("a", 100, 100), tally("b", 100, 97)]);
    assert!(!report.agrees);
    assert_eq!(
        report.lines,
        [
            "connections cross-check, node a: held 100, /metrics 100: agree",
            "connections cross-check, node b: held 100, /metrics 97: DISAGREE, the node counts 3 fewer",
            "connections cross-check over 2 nodes: held 200, /metrics 197: DISAGREE on 1 node",
        ]
    );
}

#[test]
fn a_node_that_counts_more_is_reported_with_the_difference() {
    let report = cross_check(&[tally("a", 10, 14)]);
    assert!(!report.agrees);
    assert_eq!(
        report.lines,
        [
            "connections cross-check, node a: held 10, /metrics 14: DISAGREE, the node counts 4 more",
            "connections cross-check over 1 nodes: held 10, /metrics 14: DISAGREE on 1 node",
        ]
    );
}

#[test]
fn two_nodes_that_cancel_out_still_disagree_each() {
    let report = cross_check(&[tally("a", 10, 12), tally("b", 10, 8)]);
    assert!(!report.agrees);
    assert!(
        report
            .lines
            .last()
            .is_some_and(|line| line.ends_with("DISAGREE on 2 nodes"))
    );
}
