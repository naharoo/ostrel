use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use ostrel_values::Ts;

use super::*;
use crate::ManualClock;

fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(
        Ts::try_from(1_000_000).expect("a time after the epoch"),
    ))
}

#[tokio::test]
async fn a_router_without_a_retry_asks_once() {
    let asks = AtomicU32::new(0);
    let granted = LockRetry::never()
        .until_granted(|| async {
            asks.fetch_add(1, Ordering::SeqCst);
            Ok(false)
        })
        .await
        .expect("an ask is answered");
    assert!(!granted);
    assert_eq!(asks.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_grant_at_the_first_ask_waits_for_nothing() {
    let clock = clock();
    let granted = LockRetry::on(Arc::<ManualClock>::clone(&clock))
        .until_granted(|| async { Ok(true) })
        .await
        .expect("an ask is answered");
    assert!(granted);
    assert_eq!(clock.sleepers(), 0);
}

#[tokio::test]
async fn a_claim_that_met_a_held_lock_is_granted_once_the_holder_has_let_go() {
    let clock = clock();
    let held = Arc::new(AtomicBool::new(true));
    let retry = LockRetry::on(Arc::<ManualClock>::clone(&clock));
    let waiting = tokio::spawn({
        let held = Arc::clone(&held);
        async move {
            retry
                .until_granted(|| async { Ok(!held.load(Ordering::SeqCst)) })
                .await
        }
    });
    while clock.sleepers() == 0 {
        tokio::task::yield_now().await;
    }
    assert!(
        !waiting.is_finished(),
        "the claim waits while the lock is held"
    );

    held.store(false, Ordering::SeqCst);
    clock.advance(LockRetry::PAUSE).expect("the clock moves");
    assert!(
        waiting
            .await
            .expect("the claim ends")
            .expect("the ask is answered")
    );
}

#[tokio::test]
async fn a_lock_held_through_every_ask_gives_no_grant() {
    let clock = clock();
    let asks = Arc::new(AtomicU32::new(0));
    let retry = LockRetry::on(Arc::<ManualClock>::clone(&clock)).asks(3);
    let waiting = tokio::spawn({
        let asks = Arc::clone(&asks);
        async move {
            retry
                .until_granted(|| async {
                    asks.fetch_add(1, Ordering::SeqCst);
                    Ok(false)
                })
                .await
        }
    });
    for pauses in 1..=2 {
        while clock.sleepers() < 1 {
            tokio::task::yield_now().await;
        }
        assert_eq!(asks.load(Ordering::SeqCst), pauses);
        clock.advance(LockRetry::PAUSE).expect("the clock moves");
        while asks.load(Ordering::SeqCst) == pauses {
            tokio::task::yield_now().await;
        }
    }
    assert!(
        !waiting
            .await
            .expect("the claim ends")
            .expect("the ask is answered")
    );
    assert_eq!(asks.load(Ordering::SeqCst), 3);
}
