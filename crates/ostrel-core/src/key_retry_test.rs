use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use ostrel_crypto::{DekError, ProviderError};
use ostrel_gateway_proto::identifiers::Ts;

use super::*;
use crate::test_support::{auto_local_clock, backend_clock};

fn transient() -> SealFailure {
    SealFailure::KeyUnavailable {
        transient: true,
        source: DekError::Provider(ProviderError::Unavailable {
            reason: "no route".to_owned(),
        }),
    }
}

fn refused() -> SealFailure {
    SealFailure::KeyUnavailable {
        transient: false,
        source: DekError::Provider(ProviderError::Refused {
            reason: "key disabled".to_owned(),
        }),
    }
}

async fn node_clock() -> (NodeClock, Ts) {
    let backend = crate::test_backend::FakeBackend::new(backend_clock());
    let clock = NodeClock::sync(
        auto_local_clock() as Arc<dyn ostrel_backend::Clock>,
        &backend,
    )
    .await
    .expect("the fake Backend answers its time");
    let now = clock.backend_now().expect("a time");
    (clock, now)
}

fn after(now: Ts, by: Duration) -> Ts {
    Ts::try_from(now.unix_micros() + i64::try_from(by.as_micros()).expect("a duration"))
        .expect("an instant")
}

/// A step that fails transiently `failures` times, then answers `7`, and counts its runs.
fn failing(
    failures: u32,
    runs: &Arc<AtomicU32>,
) -> impl Fn() -> std::future::Ready<Result<u32, SealFailure>> {
    let runs = Arc::clone(runs);
    move || {
        let run = runs.fetch_add(1, Ordering::SeqCst);
        std::future::ready(if run < failures {
            Err(transient())
        } else {
            Ok(7)
        })
    }
}

#[tokio::test(start_paused = true)]
async fn a_step_that_succeeds_at_once_waited_for_nothing() {
    let (clock, now) = node_clock().await;
    let runs = Arc::new(AtomicU32::new(0));

    let retried = retried_for_a_key(
        &clock,
        after(now, Duration::from_secs(30)),
        failing(0, &runs),
    )
    .await
    .expect("the step succeeds");

    assert_eq!(
        retried,
        Retried {
            value: 7,
            waited: false
        }
    );
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn a_step_that_fails_for_a_key_that_may_come_is_run_again_after_the_backoff_floor() {
    let (clock, now) = node_clock().await;
    let runs = Arc::new(AtomicU32::new(0));
    let started = clock.local().now();

    let retried = retried_for_a_key(
        &clock,
        after(now, Duration::from_secs(30)),
        failing(2, &runs),
    )
    .await
    .expect("the step succeeds at the third run");

    assert_eq!(
        retried,
        Retried {
            value: 7,
            waited: true
        }
    );
    assert_eq!(runs.load(Ordering::SeqCst), 3);
    assert_eq!(
        clock.local().now().unix_micros() - started.unix_micros(),
        100_000,
        "two waits of the backoff floor"
    );
}

#[tokio::test(start_paused = true)]
async fn a_refused_key_is_not_asked_for_again() {
    let (clock, now) = node_clock().await;
    let runs = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&runs);

    let failed = retried_for_a_key(&clock, after(now, Duration::from_secs(30)), move || {
        counted.fetch_add(1, Ordering::SeqCst);
        std::future::ready(Err::<u32, _>(refused()))
    })
    .await
    .expect_err("the key is refused");

    assert_eq!(failed.to_string(), refused().to_string());
    assert!(!failed.is_transient());
    assert_eq!(runs.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn a_key_that_never_comes_is_asked_for_until_a_wait_would_leave_under_a_try_floor_of_the_deadline()
 {
    for (due_ms, runs_expected) in [(1000, 19), (999, 18)] {
        let (clock, now) = node_clock().await;
        let runs = Arc::new(AtomicU32::new(0));

        let failed = retried_for_a_key(
            &clock,
            after(now, Duration::from_millis(due_ms)),
            failing(u32::MAX, &runs),
        )
        .await
        .expect_err("the key never comes");

        assert_eq!(failed.to_string(), transient().to_string(), "{due_ms} ms");
        assert!(failed.is_transient(), "{due_ms} ms");
        assert_eq!(runs.load(Ordering::SeqCst), runs_expected, "{due_ms} ms");
    }
}
