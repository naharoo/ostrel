use std::time::Duration;

use tokio::time::timeout;

use super::*;

#[tokio::test(start_paused = true)]
async fn a_call_stream_of_a_node_that_serves_waits() {
    let drain = Drain::default();
    let mut signal = drain.signal();

    let waited = timeout(Duration::from_secs(60), signal.drained()).await;

    assert!(
        waited.is_err(),
        "a stream of a node that is not draining keeps waiting"
    );
}

#[tokio::test(start_paused = true)]
async fn every_open_call_stream_learns_that_the_node_drains() {
    let drain = Drain::new();
    let mut first = drain.signal();
    let mut second = drain.signal();

    drain.start();

    timeout(Duration::from_secs(1), first.drained())
        .await
        .expect("the first stream learns of the drain");
    timeout(Duration::from_secs(1), second.drained())
        .await
        .expect("the second stream learns of the drain");
}

#[tokio::test(start_paused = true)]
async fn a_call_stream_that_opens_while_the_node_drains_learns_at_once() {
    let drain = Drain::new();
    drain.start();

    let mut signal = drain.signal();

    timeout(Duration::from_secs(1), signal.drained())
        .await
        .expect("a stream that opens during the drain learns of it");
}

#[tokio::test(start_paused = true)]
async fn a_second_drain_of_a_draining_node_changes_nothing() {
    let drain = Drain::new();
    let mut signal = drain.signal();

    drain.start();
    drain.start();

    timeout(Duration::from_secs(1), signal.drained())
        .await
        .expect("the stream learns of the drain once");
}

#[tokio::test(start_paused = true)]
async fn a_node_whose_drain_switch_is_gone_drains_its_call_streams() {
    let drain = Drain::new();
    let mut signal = drain.signal();

    drop(drain);

    timeout(Duration::from_secs(1), signal.drained())
        .await
        .expect("a node without a drain switch is gone, so its streams move");
}

#[test]
fn a_node_whose_drain_switch_is_gone_is_draining_as_its_streams_are_told_they_moved() {
    let drain = Drain::new();
    let signal = drain.signal();

    drop(drain);

    assert!(signal.is_draining());
}

#[test]
fn a_node_whose_switch_was_not_thrown_is_not_draining() {
    let drain = Drain::new();

    assert!(!drain.signal().is_draining());
}

#[test]
fn a_node_whose_switch_was_thrown_is_draining() {
    let drain = Drain::new();
    let signal = drain.signal();

    drain.start();

    assert!(signal.is_draining());
}
