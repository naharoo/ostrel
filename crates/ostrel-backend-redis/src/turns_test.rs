use std::num::NonZeroU32;

use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use super::*;
use crate::notifications::connection_of;

/// What a future answers when it is polled once, or nothing if it is not ready: no clock, no scheduling.
trait NowOrNever: Future + Sized {
    fn now_or_never(self) -> Option<Self::Output> {
        match pin!(self).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(output) => Some(output),
            Poll::Pending => None,
        }
    }
}

impl<F: Future> NowOrNever for F {}

const TWO: NonZeroU32 = NonZeroU32::MIN.saturating_add(1);

/// A channel name the Redis channel hash puts on pub/sub connection `index` of two.
fn name_on(index: usize, number: u32) -> String {
    (0..10_000)
        .map(|salt| format!("ostrel:turns:{number}:{salt}"))
        .find(|name| connection_of(name, TWO) == index)
        .expect("some name hashes to each connection")
}

#[tokio::test]
async fn two_subscriptions_to_channels_of_different_connections_are_in_flight_at_once() {
    let turns = Turns::new(TWO);
    let first = turns.of_channels(&[name_on(0, 1)]).await;

    let second = turns.of_channels(&[name_on(1, 2)]).now_or_never();

    assert!(
        second.is_some(),
        "the turn of connection 1 is free while connection 0's is held"
    );
    drop(first);
}

#[tokio::test]
async fn two_changes_to_channels_of_one_connection_take_turns() {
    let turns = Turns::new(TWO);
    let first = turns.of_channels(&[name_on(0, 1)]).await;

    assert!(
        turns.of_channels(&[name_on(0, 2)]).now_or_never().is_none(),
        "the second waits while the first holds the connection"
    );
    drop(first);

    assert!(
        turns.of_channels(&[name_on(0, 2)]).now_or_never().is_some(),
        "and has its turn once the first is over"
    );
}

#[tokio::test]
async fn a_change_to_channels_of_both_connections_waits_for_each_and_holds_both() {
    let turns = Turns::new(TWO);
    let on_second = turns.of_channels(&[name_on(1, 1)]).await;

    let named = [name_on(0, 2), name_on(1, 3)];
    let mut both = pin!(turns.of_channels(&named));
    assert!(
        both.as_mut().now_or_never().is_none(),
        "it waits for connection 1"
    );
    assert!(
        turns.of_channels(&[name_on(0, 4)]).now_or_never().is_none(),
        "it holds the turn of connection 0 it has while it waits for connection 1: taking them in order is what keeps two changes from waiting for each other"
    );
    drop(on_second);
    let held = both.await;

    assert!(
        turns.of_channels(&[name_on(0, 5)]).now_or_never().is_none(),
        "it holds connection 0 now"
    );
    assert!(
        turns.of_channels(&[name_on(1, 6)]).now_or_never().is_none(),
        "and connection 1"
    );
    drop(held);
}

#[tokio::test]
async fn changes_that_name_the_connections_in_opposite_orders_do_not_wait_for_each_other_forever() {
    let turns = Arc::new(Turns::new(TWO));
    let one = {
        let turns = Arc::clone(&turns);
        tokio::spawn(async move {
            for round in 0..200 {
                let _held = turns
                    .of_channels(&[name_on(0, round), name_on(1, round)])
                    .await;
                tokio::task::yield_now().await;
            }
        })
    };
    let other = {
        let turns = Arc::clone(&turns);
        tokio::spawn(async move {
            for round in 0..200 {
                let _held = turns
                    .of_channels(&[name_on(1, round), name_on(0, round)])
                    .await;
                tokio::task::yield_now().await;
            }
        })
    };

    let (one, other) = tokio::join!(one, other);

    assert!(one.is_ok() && other.is_ok());
}

#[tokio::test]
async fn names_of_one_connection_given_twice_take_its_turn_once() {
    let turns = Turns::new(TWO);

    let held = turns
        .of_channels(&[name_on(0, 1), name_on(0, 2), name_on(0, 1)])
        .now_or_never();

    assert!(held.is_some(), "a change does not wait for its own turn");
}

#[tokio::test]
async fn a_connection_that_reopens_takes_only_its_own_turn() {
    let turns = Turns::new(TWO);
    let _on_first = turns.of_channels(&[name_on(0, 1)]).await;

    assert!(
        turns.of_connection(1).now_or_never().is_some(),
        "the other connection reopens meanwhile"
    );
    assert!(turns.of_connection(0).now_or_never().is_none());
}
