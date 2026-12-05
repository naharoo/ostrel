use std::time::Duration;

use super::*;

#[tokio::test(start_paused = true)]
async fn a_handler_waits_at_a_gate_until_it_is_released() {
    let gates = Gates::default();
    let waiting = tokio::spawn({
        let gates = gates.clone();
        async move { gates.wait("first").await }
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!waiting.is_finished(), "the gate is closed");

    gates.release("first");

    waiting.await.expect("the handler passes the open gate");
}

#[tokio::test(start_paused = true)]
async fn a_gate_released_before_a_handler_arrives_lets_it_through_at_once() {
    let gates = Gates::default();
    gates.release("first");

    tokio::time::timeout(Duration::from_secs(1), gates.wait("first"))
        .await
        .expect("an open gate does not hold a handler");
}

#[tokio::test(start_paused = true)]
async fn releasing_one_gate_leaves_another_closed() {
    let gates = Gates::default();
    let other = tokio::spawn({
        let gates = gates.clone();
        async move { gates.wait("second").await }
    });

    gates.release("first");
    tokio::time::sleep(Duration::from_secs(1)).await;

    assert!(!other.is_finished());
    other.abort();
}
