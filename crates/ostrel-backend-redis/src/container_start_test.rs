use std::path::PathBuf;
use std::time::Duration;

use std::sync::atomic::{AtomicU16, Ordering};

use crate::container_start::{QUEUE, StartSlotError, permit_in, started_in_one_slot};

const WITHIN: Duration = Duration::from_secs(30);

/// A directory of the test's own, removed with it.
struct Own(PathBuf);

impl Own {
    fn new(test: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "ostrel-container-start-{test}-{}",
            uuid::Uuid::now_v7().simple()
        ));
        std::fs::create_dir_all(&dir).expect("a directory of the test's own");
        Self(dir)
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        let _removed = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test(start_paused = true)]
async fn every_slot_is_given_once_and_no_more_while_held() {
    let own = Own::new("slots");
    let first = permit_in(&own.0, 2, WITHIN).await.expect("the first slot");
    let second = permit_in(&own.0, 2, WITHIN).await.expect("the second slot");

    let refused = permit_in(&own.0, 2, Duration::from_secs(1))
        .await
        .expect_err("no third slot while two are held");

    assert!(
        matches!(
            refused,
            StartSlotError::Queued { slots: 2, within } if within == Duration::from_secs(1)
        ),
        "{refused:?}"
    );
    drop((first, second));
}

#[tokio::test(start_paused = true)]
async fn a_slot_released_is_given_again() {
    let own = Own::new("released");
    let held = permit_in(&own.0, 1, WITHIN).await.expect("the only slot");
    permit_in(&own.0, 1, Duration::from_secs(1))
        .await
        .expect_err("held");

    drop(held);

    permit_in(&own.0, 1, WITHIN)
        .await
        .expect("the slot is free again");
}

#[tokio::test(start_paused = true)]
async fn a_waiter_is_given_the_slot_the_moment_its_holder_drops_it() {
    let own = Own::new("waiter");
    let held = permit_in(&own.0, 1, WITHIN).await.expect("the only slot");
    let directory = own.0.clone();
    let waiting = tokio::spawn(async move { permit_in(&directory, 1, WITHIN).await.map(drop) });
    // The waiter polls every interval of the paused clock; once it has failed one try, the slot is released.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(
        !waiting.is_finished(),
        "the waiter took a slot that is held"
    );

    drop(held);

    waiting
        .await
        .expect("the waiter ran")
        .expect("the waiter was given the slot");
}

#[tokio::test(start_paused = true)]
async fn the_starts_of_a_test_all_run_in_the_one_slot_it_took_and_the_slot_is_free_after_them() {
    let own = Own::new("one-slot");
    let began = AtomicU16::new(0);
    let (began_ref, directory) = (&began, &own.0);

    let started = started_in_one_slot(&own.0, 1, WITHIN, 3, || async move {
        let held = permit_in(directory, 1, Duration::from_secs(1))
            .await
            .expect_err("the slot of the test is held while each container starts");
        assert!(matches!(held, StartSlotError::Queued { .. }), "{held:?}");
        Ok::<_, StartSlotError>(began_ref.fetch_add(1, Ordering::SeqCst))
    })
    .await
    .expect("the starts");

    assert_eq!(started, [0, 1, 2]);
    permit_in(&own.0, 1, WITHIN)
        .await
        .expect("the slot is free once the starts ended");
}

#[tokio::test(start_paused = true)]
async fn a_start_that_fails_ends_the_rest_and_gives_the_slot_back() {
    let own = Own::new("failed-start");
    let began = AtomicU16::new(0);
    let began_ref = &began;

    let failed = started_in_one_slot(&own.0, 1, WITHIN, 3, || async move {
        match began_ref.fetch_add(1, Ordering::SeqCst) {
            0 => Ok(()),
            _ => Err(StartSlotError::Queued {
                slots: 0,
                within: Duration::ZERO,
            }),
        }
    })
    .await;

    assert!(failed.is_err());
    assert_eq!(
        began.load(Ordering::SeqCst),
        2,
        "no start after the failed one"
    );
    permit_in(&own.0, 1, WITHIN)
        .await
        .expect("the slot is free after the failure");
}

#[tokio::test(start_paused = true)]
async fn a_waiter_outlasts_a_queue_hours_long_before_it_is_given_the_slot() {
    let own = Own::new("long-queue");
    let held = permit_in(&own.0, 1, WITHIN).await.expect("the only slot");
    let directory = own.0.clone();
    let waiting = tokio::spawn(async move { permit_in(&directory, 1, QUEUE).await.map(drop) });

    tokio::time::sleep(Duration::from_hours(2)).await;
    assert!(
        !waiting.is_finished(),
        "the waiter ended while the slot was held"
    );

    drop(held);

    waiting
        .await
        .expect("the waiter ran")
        .expect("the waiter was given the slot after two hours");
}
