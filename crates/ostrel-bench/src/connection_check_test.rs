use std::time::Duration;

use super::{Tally, count_when_settled, cross_check, open_connections, tallies_of};

const NO_PACE: Duration = Duration::ZERO;

fn tally(node: &str, opened: u64, reported: u64) -> Tally {
    Tally {
        node: node.to_owned(),
        opened,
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
            "connections cross-check, node a: opened 100, /metrics 100: agree",
            "connections cross-check, node b: opened 100, /metrics 100: agree",
            "connections cross-check, node c: opened 100, /metrics 100: agree",
            "connections cross-check over 3 nodes: opened 300, /metrics 300: agree",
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
            "connections cross-check, node a: opened 100, /metrics 100: agree",
            "connections cross-check, node b: opened 100, /metrics 97: DISAGREE, the node counts 3 fewer",
            "connections cross-check over 2 nodes: opened 200, /metrics 197: DISAGREE on 1 node",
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
            "connections cross-check, node a: opened 10, /metrics 14: DISAGREE, the node counts 4 more",
            "connections cross-check over 1 nodes: opened 10, /metrics 14: DISAGREE on 1 node",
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

fn names() -> Vec<String> {
    ["a", "b", "c"].map(str::to_owned).to_vec()
}

#[test]
fn a_node_reports_the_increase_of_its_gauge_over_what_the_harness_opened() {
    assert_eq!(
        tallies_of(&names(), &[100, 100, 100], &[3, 4, 5], &[103, 104, 105]),
        vec![
            tally("a", 100, 100),
            tally("b", 100, 100),
            tally("c", 100, 100)
        ]
    );
}

#[test]
fn a_node_that_counts_fewer_than_opened_shows_the_difference() {
    let tallies = tallies_of(&names(), &[100, 100, 100], &[3, 4, 5], &[103, 100, 105]);
    assert_eq!(tallies.get(1), Some(&tally("b", 100, 96)));
    let report = cross_check(&tallies);
    assert!(!report.agrees);
    assert_eq!(
        report.lines.get(1).map(String::as_str),
        Some(
            "connections cross-check, node b: opened 100, /metrics 96: DISAGREE, the node counts 4 fewer"
        )
    );
}

#[test]
fn a_gauge_that_went_down_reports_none_and_disagrees() {
    let tallies = tallies_of(&names(), &[10, 10, 10], &[50, 4, 5], &[20, 14, 15]);
    assert_eq!(tallies.first(), Some(&tally("a", 10, 0)));
    assert!(!cross_check(&tallies).agrees);
}

#[test]
fn the_samples_of_one_listener_are_summed() {
    let text = "ostrel_connections{listener=\"grpc\",node=\"a\"} 7\nostrel_connections{listener=\"grpc\",node=\"b\"} 5\nostrel_connections{listener=\"ops\"} 1\n";
    assert_eq!(open_connections(text, "grpc"), Some(12));
}

fn scripted(counts: &[u64]) -> impl AsyncFnMut() -> Result<u64, String> {
    let mut left: Vec<u64> = counts.iter().rev().copied().collect();
    async move || left.pop().ok_or_else(|| "read too often".to_owned())
}

#[tokio::test]
async fn a_gauge_already_at_what_is_expected_is_read_once() {
    let counted = count_when_settled(5, NO_PACE, 7, scripted(&[7])).await;

    assert_eq!(counted, Ok(7));
}

#[tokio::test]
async fn a_gauge_still_closing_connections_is_read_until_it_reaches_what_is_expected() {
    let counted = count_when_settled(5, NO_PACE, 3, scripted(&[5, 4, 3])).await;

    assert_eq!(counted, Ok(3));
}

#[tokio::test]
async fn a_gauge_that_never_reaches_what_is_expected_is_told_as_the_last_read_after_exactly_the_reads_allowed()
 {
    let counted = count_when_settled(3, NO_PACE, 3, scripted(&[5, 5, 4])).await;

    assert_eq!(counted, Ok(4));
}

#[tokio::test]
async fn a_gauge_that_cannot_be_read_fails_with_the_reason() {
    let counted = count_when_settled(3, NO_PACE, 3, scripted(&[5])).await;

    assert_eq!(counted, Err("read too often".to_owned()));
}
