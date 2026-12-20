use futures_util::FutureExt as _;
use ostrel_gateway_proto::identifiers::CallId;

use super::*;

#[tokio::test]
async fn a_party_watching_a_call_is_woken_when_the_node_completes_it() {
    let wakes = LocalCallWakes::new();
    let call_id = CallId::generate();
    let watching = wakes.watching(call_id);

    wakes.completed(call_id);

    assert!(watching.woken().now_or_never().is_some());
}

#[tokio::test]
async fn a_completion_before_the_party_waits_is_not_lost() {
    let wakes = LocalCallWakes::new();
    let call_id = CallId::generate();
    let watching = wakes.watching(call_id);
    wakes.completed(call_id);

    watching.woken().await;
    let second = watching.woken().now_or_never();

    assert!(second.is_none(), "one completion wakes one wait");
}

#[tokio::test]
async fn the_completion_of_another_call_wakes_no_one() {
    let wakes = LocalCallWakes::new();
    let watching = wakes.watching(CallId::generate());

    wakes.completed(CallId::generate());

    assert!(watching.woken().now_or_never().is_none());
}

#[tokio::test]
async fn every_party_watching_the_call_is_woken() {
    let wakes = LocalCallWakes::new();
    let call_id = CallId::generate();
    let first = wakes.watching(call_id);
    let second = wakes.watching(call_id);

    wakes.completed(call_id);

    assert_eq!(
        (
            first.woken().now_or_never().is_some(),
            second.woken().now_or_never().is_some()
        ),
        (true, true)
    );
}

#[tokio::test]
async fn a_party_that_stops_watching_leaves_nothing_behind() {
    let wakes = LocalCallWakes::new();
    let call_id = CallId::generate();
    let staying = wakes.watching(call_id);
    let leaving = wakes.watching(call_id);
    assert_eq!(wakes.watched_calls(), 1);

    drop(leaving);
    wakes.completed(call_id);
    assert!(staying.woken().now_or_never().is_some());
    drop(staying);

    assert_eq!(wakes.watched_calls(), 0);
}
