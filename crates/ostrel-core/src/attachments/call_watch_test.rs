use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use ostrel_backend::types::{CallState, Channel, Delivery, Event, StreamDirection, StreamRef};
use ostrel_gateway_proto::identifiers::CallId;

use super::*;
use crate::test_backend::{FailingMethod, FakeBackend, FakeCall};
use crate::test_support::{backend_clock, local_clock};

const BOUND: Duration = Duration::from_secs(60);

fn publishing_backend() -> FakeBackend {
    let backend = FakeBackend::new(backend_clock());
    backend.notifying();
    backend
}

fn changed(call_id: CallId) -> Event {
    Event::CallChanged {
        call_id,
        state: CallState::Completed,
    }
}

async fn is_pending(watch: &mut CallWatch) -> bool {
    tokio::time::timeout(BOUND, watch.changed()).await.is_err()
}

#[tokio::test(start_paused = true)]
async fn a_watch_resolves_when_its_call_changes_and_not_before() {
    let backend = publishing_backend();
    let call_id = CallId::generate();
    let mut watch = CallWatch::open(&backend, &*local_clock(), call_id).await;
    assert!(is_pending(&mut watch).await, "nothing changed yet");

    backend
        .notify(Channel::Call(call_id), changed(call_id))
        .await
        .unwrap();

    assert!(!is_pending(&mut watch).await);
}

#[tokio::test(start_paused = true)]
async fn a_change_of_another_call_does_not_resolve_it() {
    let backend = publishing_backend();
    let (call_id, other) = (CallId::generate(), CallId::generate());
    let mut watch = CallWatch::open(&backend, &*local_clock(), call_id).await;
    let _other_watch = CallWatch::open(&backend, &*local_clock(), other).await;

    backend
        .notify(Channel::Call(other), changed(other))
        .await
        .unwrap();

    assert!(is_pending(&mut watch).await);
}

#[tokio::test(start_paused = true)]
async fn each_change_resolves_it_once_whether_a_duplicate_or_out_of_order() {
    let backend = publishing_backend();
    let call_id = CallId::generate();
    let mut watch = CallWatch::open(&backend, &*local_clock(), call_id).await;
    for state in [
        CallState::Completed,
        CallState::Running,
        CallState::Completed,
    ] {
        backend
            .notify(
                Channel::Call(call_id),
                Event::CallChanged { call_id, state },
            )
            .await
            .unwrap();
    }

    for _ in 0..3 {
        assert!(!is_pending(&mut watch).await);
    }
    assert!(is_pending(&mut watch).await, "three changes, three wakes");
}

#[tokio::test(start_paused = true)]
async fn a_watch_the_backend_refused_never_resolves_and_leaves_the_call_to_its_poll() {
    let backend = publishing_backend();
    backend.fail(FailingMethod::Subscribe, 1);
    let call_id = CallId::generate();

    let mut watch = CallWatch::open(&backend, &*local_clock(), call_id).await;

    assert_eq!(backend.open_subscriptions(), 0);
    assert!(is_pending(&mut watch).await);
}

#[tokio::test(start_paused = true)]
async fn a_watch_whose_subscription_ended_never_resolves_and_never_spins() {
    let backend = publishing_backend();
    let call_id = CallId::generate();
    let mut watch = CallWatch::open(&backend, &*local_clock(), call_id).await;

    backend.end_subscriptions();

    assert!(is_pending(&mut watch).await);
    assert!(is_pending(&mut watch).await);
}

#[tokio::test(start_paused = true)]
async fn dropping_a_watch_closes_its_subscription_and_leaves_the_others() {
    let backend = publishing_backend();
    let call_id = CallId::generate();
    let dropped = CallWatch::open(&backend, &*local_clock(), call_id).await;
    let mut kept = CallWatch::open(&backend, &*local_clock(), call_id).await;
    assert_eq!(backend.open_subscriptions(), 2);

    drop(dropped);
    backend
        .notify(Channel::Call(call_id), changed(call_id))
        .await
        .unwrap();

    assert_eq!(backend.open_subscriptions(), 1);
    assert!(!is_pending(&mut kept).await);
}

#[tokio::test(start_paused = true)]
async fn a_subscription_held_longer_than_the_bound_in_real_time_is_waited_for_while_the_nodes_clock_stands_still()
 {
    let backend = publishing_backend();
    let call_id = CallId::generate();
    let clock = local_clock();
    let gate = backend.hold_next_subscribe();
    let opening = CallWatch::open(&backend, &*clock, call_id);
    let mut opening = std::pin::pin!(opening);
    tokio::select! {
        biased;
        _ = &mut opening => panic!("the watch opened while its subscription was held"),
        () = gate.entered() => {}
    }

    let waited = tokio::time::timeout(CallWatch::OPEN_BOUND * 4, &mut opening).await;
    assert!(
        waited.is_err(),
        "the bound is a time of the node's clock, which stood still"
    );
    gate.release();

    let watch = tokio::time::timeout(BOUND, opening)
        .await
        .expect("the open ended once the Backend subscribed");
    assert!(watch.is_subscribed());
}

#[tokio::test(start_paused = true)]
async fn a_subscription_the_backend_has_not_made_when_the_nodes_clock_reaches_the_bound_is_given_up()
 {
    let backend = publishing_backend();
    let call_id = CallId::generate();
    let clock = local_clock();
    let gate = backend.hold_next_subscribe();
    let opening = CallWatch::open(&backend, &*clock, call_id);
    let mut opening = std::pin::pin!(opening);
    tokio::select! {
        biased;
        _ = &mut opening => panic!("the watch opened while its subscription was held"),
        () = gate.entered() => {}
    }

    clock
        .advance(CallWatch::OPEN_BOUND)
        .expect("test time stays in range");

    let mut watch = tokio::time::timeout(BOUND, opening)
        .await
        .expect("the open ended once the clock reached the bound");
    assert!(!watch.is_subscribed());
    assert!(is_pending(&mut watch).await, "an unwatched call only polls");
    gate.release();
}

#[tokio::test(start_paused = true)]
async fn a_subscription_answered_just_inside_the_bound_is_a_watch_that_resolves() {
    let backend = publishing_backend();
    let call_id = CallId::generate();
    let gate = backend.hold_next_subscribe();
    let clock = local_clock();
    let opening = CallWatch::open(&backend, &*clock, call_id);
    let mut opening = std::pin::pin!(opening);
    tokio::select! {
        biased;
        _ = &mut opening => panic!("the watch opened while its subscription was held"),
        () = gate.entered() => {}
    }
    gate.release();

    let mut watch = opening.await;
    backend
        .notify(Channel::Call(call_id), changed(call_id))
        .await
        .unwrap();

    assert!(!is_pending(&mut watch).await);
}

/// How many holders a mark has besides the test: the watch that holds it, or none.
fn holders_of(mark: &Arc<()>) -> usize {
    Arc::strong_count(mark) - 1
}

#[tokio::test(start_paused = true)]
async fn a_watch_with_a_subscription_holds_its_mark_until_it_is_dropped() {
    let backend = publishing_backend();
    let mark = Arc::new(());

    let watch = CallWatch::open(&backend, &*local_clock(), CallId::generate())
        .await
        .marked_while_subscribed(|| Arc::clone(&mark));

    assert!(watch.is_subscribed());
    assert_eq!(holders_of(&mark), 1);
    drop(watch);
    assert_eq!(holders_of(&mark), 0);
}

#[tokio::test(start_paused = true)]
async fn a_watch_the_backend_refused_holds_no_mark() {
    let backend = publishing_backend();
    backend.fail(FailingMethod::Subscribe, 1);
    let mark = Arc::new(());

    let watch = CallWatch::open(&backend, &*local_clock(), CallId::generate())
        .await
        .marked_while_subscribed(|| Arc::clone(&mark));

    assert!(!watch.is_subscribed());
    assert_eq!(holders_of(&mark), 0);
}

#[tokio::test(start_paused = true)]
async fn a_watch_the_backend_did_not_open_in_time_holds_no_mark() {
    let backend = publishing_backend();
    let gate = backend.hold_next_subscribe();
    let mark = Arc::new(());
    let clock = local_clock();
    let opening = CallWatch::open(&backend, &*clock, CallId::generate());
    let mut opening = std::pin::pin!(opening);
    tokio::select! {
        biased;
        _ = &mut opening => panic!("the watch opened while its subscription was held"),
        () = gate.entered() => {}
    }
    clock
        .advance(CallWatch::OPEN_BOUND)
        .expect("test time stays in range");

    let watch = tokio::time::timeout(BOUND, opening)
        .await
        .expect("the open ended once the clock reached the bound")
        .marked_while_subscribed(|| Arc::clone(&mark));

    assert!(!watch.is_subscribed());
    assert_eq!(holders_of(&mark), 0);
}

#[tokio::test(start_paused = true)]
async fn an_unwatched_call_holds_no_mark() {
    let mark = Arc::new(());

    let watch =
        CallWatch::unwatched(CallId::generate()).marked_while_subscribed(|| Arc::clone(&mark));

    assert!(!watch.is_subscribed());
    assert_eq!(holders_of(&mark), 0);
}

#[tokio::test(start_paused = true)]
async fn a_watch_whose_subscription_ended_drops_its_mark_when_it_finds_out() {
    let backend = publishing_backend();
    let mark = Arc::new(());
    let mut watch = CallWatch::open(&backend, &*local_clock(), CallId::generate())
        .await
        .marked_while_subscribed(|| Arc::clone(&mark));

    backend.end_subscriptions();
    assert!(is_pending(&mut watch).await);

    assert!(!watch.is_subscribed());
    assert_eq!(holders_of(&mark), 0);
}

#[tokio::test(start_paused = true)]
async fn a_change_of_the_call_does_not_end_the_hold_of_the_mark() {
    let backend = publishing_backend();
    let call_id = CallId::generate();
    let mark = Arc::new(());
    let mut watch = CallWatch::open(&backend, &*local_clock(), call_id)
        .await
        .marked_while_subscribed(|| Arc::clone(&mark));
    backend
        .notify(Channel::Call(call_id), changed(call_id))
        .await
        .unwrap();

    assert!(!is_pending(&mut watch).await);

    assert!(watch.is_subscribed());
    assert_eq!(holders_of(&mark), 1);
}

#[tokio::test(start_paused = true)]
async fn a_watch_without_a_subscription_never_asks_for_its_mark() {
    let asked = std::sync::atomic::AtomicBool::new(false);

    let _watch = CallWatch::unwatched(CallId::generate()).marked_while_subscribed(|| {
        asked.store(true, std::sync::atomic::Ordering::SeqCst);
    });

    assert!(!asked.load(std::sync::atomic::Ordering::SeqCst));
}

fn activity(call_id: CallId) -> Event {
    Event::StreamActivity {
        stream: StreamRef {
            call_id,
            direction: StreamDirection::Up,
        },
    }
}

async fn woken_within_bound(watch: &mut CallWatch) -> Option<Woken> {
    tokio::time::timeout(BOUND, watch.woken()).await.ok()
}

#[tokio::test(start_paused = true)]
async fn a_watch_says_a_call_changed_when_it_did() {
    let backend = publishing_backend();
    let call_id = CallId::generate();
    let mut watch = CallWatch::open(&backend, &*local_clock(), call_id).await;
    assert_eq!(woken_within_bound(&mut watch).await, None);

    backend
        .notify(Channel::Call(call_id), changed(call_id))
        .await
        .unwrap();

    assert_eq!(woken_within_bound(&mut watch).await, Some(Woken::Call));
}

#[tokio::test(start_paused = true)]
async fn a_watch_says_a_stream_had_activity_when_it_did() {
    let backend = publishing_backend();
    let call_id = CallId::generate();
    let mut watch = CallWatch::open(&backend, &*local_clock(), call_id).await;

    backend
        .notify(Channel::Call(call_id), activity(call_id))
        .await
        .unwrap();

    assert_eq!(woken_within_bound(&mut watch).await, Some(Woken::Stream));
}

#[tokio::test(start_paused = true)]
async fn the_activity_of_another_calls_stream_does_not_wake_it() {
    let backend = publishing_backend();
    let (call_id, other) = (CallId::generate(), CallId::generate());
    let mut watch = CallWatch::open(&backend, &*local_clock(), call_id).await;
    let _other_watch = CallWatch::open(&backend, &*local_clock(), other).await;

    backend
        .notify(Channel::Call(other), activity(other))
        .await
        .unwrap();

    assert_eq!(woken_within_bound(&mut watch).await, None);
}

#[tokio::test(start_paused = true)]
async fn stream_activity_and_a_change_are_told_in_the_order_they_came() {
    let backend = publishing_backend();
    let call_id = CallId::generate();
    let mut watch = CallWatch::open(&backend, &*local_clock(), call_id).await;
    for event in [activity(call_id), changed(call_id), activity(call_id)] {
        backend.notify(Channel::Call(call_id), event).await.unwrap();
    }

    let mut told = Vec::new();
    for _ in 0..3 {
        told.push(woken_within_bound(&mut watch).await);
    }

    assert_eq!(
        told,
        [Some(Woken::Stream), Some(Woken::Call), Some(Woken::Stream)]
    );
    assert_eq!(woken_within_bound(&mut watch).await, None);
}

#[tokio::test(start_paused = true)]
async fn waiting_for_a_change_passes_over_stream_activity() {
    let backend = publishing_backend();
    let call_id = CallId::generate();
    let mut watch = CallWatch::open(&backend, &*local_clock(), call_id).await;
    backend
        .notify(Channel::Call(call_id), activity(call_id))
        .await
        .unwrap();
    assert!(is_pending(&mut watch).await, "activity is not a change");

    backend
        .notify(Channel::Call(call_id), changed(call_id))
        .await
        .unwrap();

    assert!(!is_pending(&mut watch).await);
}

#[tokio::test(start_paused = true)]
async fn a_watch_that_holds_no_subscription_wakes_for_nothing() {
    let call_id = CallId::generate();
    let mut watch = CallWatch::unwatched(call_id);

    assert_eq!(woken_within_bound(&mut watch).await, None);
}

#[tokio::test(start_paused = true)]
async fn a_watch_with_a_local_wake_resolves_when_the_node_completes_the_call_though_the_backend_says_nothing()
 {
    let wakes = crate::local_call_wakes::LocalCallWakes::new();
    let call_id = CallId::generate();
    let mut watch = CallWatch::unwatched(call_id).with_local(wakes.watching(call_id));
    assert!(is_pending(&mut watch).await, "nothing completed yet");

    wakes.completed(call_id);

    assert!(!is_pending(&mut watch).await);
}

fn delivery_notices(call_id: CallId, notices: Vec<Delivery>) -> CallWatch {
    let events = futures_util::stream::iter(notices.into_iter().map(Event::Delivery))
        .chain(futures_util::stream::pending());
    CallWatch::from_events(call_id, Box::pin(events))
}

#[tokio::test(start_paused = true)]
async fn a_watch_with_a_subscription_nothing_interrupted_is_delivering() {
    let backend = publishing_backend();
    let watch = CallWatch::open(&backend, &*local_clock(), CallId::generate()).await;

    assert!(watch.is_delivering());
}

#[tokio::test(start_paused = true)]
async fn a_watch_with_no_subscription_is_not_delivering() {
    assert!(!CallWatch::unwatched(CallId::generate()).is_delivering());
    let backend = publishing_backend();
    backend.fail(FailingMethod::Subscribe, 1);
    let refused = CallWatch::open(&backend, &*local_clock(), CallId::generate()).await;
    assert!(!refused.is_delivering());
}

#[tokio::test(start_paused = true)]
async fn a_watch_whose_subscription_ended_is_not_delivering_once_it_finds_out() {
    let backend = publishing_backend();
    let mut watch = CallWatch::open(&backend, &*local_clock(), CallId::generate()).await;
    backend.end_subscriptions();
    assert!(is_pending(&mut watch).await);

    assert!(!watch.is_delivering());
}

#[tokio::test(start_paused = true)]
async fn an_interrupted_delivery_wakes_the_watch_to_read_and_leaves_it_not_delivering() {
    let mut watch = delivery_notices(CallId::generate(), vec![Delivery::Interrupted]);

    assert_eq!(woken_within_bound(&mut watch).await, Some(Woken::Call));

    assert!(!watch.is_delivering());
}

#[tokio::test(start_paused = true)]
async fn a_resumed_delivery_wakes_the_watch_to_read_and_leaves_it_delivering() {
    let mut watch = delivery_notices(
        CallId::generate(),
        vec![Delivery::Interrupted, Delivery::Resumed],
    );
    assert_eq!(woken_within_bound(&mut watch).await, Some(Woken::Call));
    assert!(!watch.is_delivering());

    assert_eq!(woken_within_bound(&mut watch).await, Some(Woken::Call));

    assert!(watch.is_delivering());
}

#[tokio::test(start_paused = true)]
async fn waiting_for_a_change_ends_with_a_resumed_delivery_since_a_change_may_be_among_those_lost()
{
    let mut watch = delivery_notices(CallId::generate(), vec![Delivery::Resumed]);

    assert!(!is_pending(&mut watch).await);
}

fn silent_backend() -> FakeBackend {
    FakeBackend::new(backend_clock())
}

#[tokio::test(start_paused = true)]
async fn opening_a_watch_on_a_backend_that_publishes_notifications_subscribes_to_the_channel_of_the_call()
 {
    let backend = publishing_backend();
    let call_id = CallId::generate();

    let watch = CallWatch::open(&backend, &*local_clock(), call_id).await;

    assert_eq!(
        backend.take_calls(),
        vec![FakeCall::Subscribe(vec![Channel::Call(call_id)])]
    );
    assert!(watch.is_subscribed());
    assert!(watch.is_delivering());
}

#[tokio::test(start_paused = true)]
async fn a_watch_on_a_backend_that_publishes_nothing_never_subscribes_and_is_never_delivering() {
    let backend = silent_backend();
    let mut watch = CallWatch::open(&backend, &*local_clock(), CallId::generate()).await;

    assert!(
        is_pending(&mut watch).await,
        "nothing can wake an unwatched call"
    );

    assert_eq!(backend.take_calls(), Vec::<FakeCall>::new());
    assert_eq!(backend.open_subscriptions(), 0);
    assert!(!watch.is_subscribed());
    assert!(!watch.is_delivering());
}

#[tokio::test(start_paused = true)]
async fn a_watch_on_a_backend_that_publishes_nothing_opens_without_waiting_for_a_subscription() {
    let backend = silent_backend();
    let gate = backend.hold_next_subscribe();
    let clock = local_clock();

    let opened = tokio::time::timeout(
        BOUND,
        CallWatch::open(&backend, &*clock, CallId::generate()),
    )
    .await;

    let watch = opened.expect("the open waited for a subscription it should not have asked for");
    assert!(!watch.is_delivering());
    assert_eq!(backend.take_calls(), Vec::<FakeCall>::new());
    gate.release();
}

#[tokio::test(start_paused = true)]
async fn a_watch_on_a_backend_that_publishes_nothing_stays_not_delivering_when_the_node_completes_the_call_itself()
 {
    let wakes = crate::local_call_wakes::LocalCallWakes::new();
    let call_id = CallId::generate();
    let backend = silent_backend();
    let mut watch = CallWatch::open(&backend, &*local_clock(), call_id)
        .await
        .with_local(wakes.watching(call_id));

    wakes.completed(call_id);

    assert!(!is_pending(&mut watch).await);
    assert!(!watch.is_delivering());
    assert_eq!(backend.take_calls(), Vec::<FakeCall>::new());
}
