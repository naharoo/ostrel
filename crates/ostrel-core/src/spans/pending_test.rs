use std::future::poll_fn;
use std::pin::pin;
use std::task::Poll;

use super::*;

/// Whether `idle` is still waiting, polled once.
async fn waiting(idle: &mut std::pin::Pin<&mut impl Future<Output = ()>>) -> bool {
    poll_fn(|cx| Poll::Ready(idle.as_mut().poll(cx).is_pending())).await
}

#[tokio::test]
async fn nothing_pending_is_idle_at_once() {
    PendingEnds::new(2).idle().await;
}

#[tokio::test]
async fn room_is_taken_up_to_the_limit_and_given_back_by_dropping_what_took_it() {
    let pending = PendingEnds::new(2);

    let first = pending.reserve();
    let second = pending.reserve();
    let third = pending.reserve();

    assert_eq!(
        (first.is_some(), second.is_some(), third.is_some()),
        (true, true, false)
    );
    drop(first);
    assert!(pending.reserve().is_some());
}

#[tokio::test]
async fn a_pending_description_holds_idle_until_it_finishes() {
    let pending = PendingEnds::new(2);
    let first = pending.reserve();
    let second = pending.reserve();
    let mut idle = pin!(pending.idle());

    assert!(waiting(&mut idle).await, "two are pending");
    drop(first);
    assert!(waiting(&mut idle).await, "one is pending");
    drop(second);
    idle.await;
}

#[tokio::test]
async fn a_clone_shares_the_room_and_the_idleness() {
    let pending = PendingEnds::new(1);
    let clone = pending.clone();

    let taken = clone.reserve();

    assert!(taken.is_some());
    assert!(pending.reserve().is_none());
    let mut idle = pin!(pending.idle());
    assert!(waiting(&mut idle).await);
    drop(taken);
    idle.await;
}

#[tokio::test]
async fn the_descriptions_in_flight_are_counted_up_to_the_limit_and_given_back_by_dropping() {
    let pending = PendingEnds::new(2);
    assert_eq!(pending.in_flight(), 0);

    let first = pending.reserve();
    let second = pending.reserve();
    let refused = pending.reserve();
    assert_eq!(
        pending.in_flight(),
        2,
        "a refused reservation is not counted"
    );

    drop(first);
    assert_eq!(pending.in_flight(), 1);
    drop((second, refused));
    assert_eq!(pending.in_flight(), 0);
}
