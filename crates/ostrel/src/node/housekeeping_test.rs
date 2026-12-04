use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::*;

#[tokio::test(start_paused = true)]
async fn a_repeated_warning_is_given_at_once_and_then_every_interval() {
    let given = AtomicUsize::new(0);
    let every = Duration::from_secs(10);
    let stop = tokio::time::sleep(every * 2 + Duration::from_secs(1));

    repeat(
        every,
        || {
            let _given = given.fetch_add(1, Ordering::Relaxed);
        },
        stop,
    )
    .await;

    assert_eq!(
        given.load(Ordering::Relaxed),
        3,
        "at once, after one interval and after the second"
    );
}

#[tokio::test(start_paused = true)]
async fn a_repeated_warning_is_given_once_when_the_node_stops_before_the_first_interval() {
    let given = AtomicUsize::new(0);
    let stop = tokio::time::sleep(Duration::from_secs(1));

    repeat(
        Duration::from_secs(10),
        || {
            let _given = given.fetch_add(1, Ordering::Relaxed);
        },
        stop,
    )
    .await;

    assert_eq!(given.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_repeated_warning_stops_with_the_node() {
    let given = AtomicUsize::new(0);

    repeat(
        Duration::from_secs(10),
        || {
            let _given = given.fetch_add(1, Ordering::Relaxed);
        },
        std::future::ready(()),
    )
    .await;

    assert_eq!(
        given.load(Ordering::Relaxed),
        1,
        "the first warning is given before the first wait"
    );
}

#[test]
fn the_in_memory_backend_is_warned_about_every_ten_minutes() {
    assert_eq!(SINGLE_REPLICA_WARNING_INTERVAL, Duration::from_mins(10));
}
