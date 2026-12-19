use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use ostrel_sdk::{Moment, TimeSource as _, Wait};

use super::ManualClock;

const HEARTBEAT: Wait = Wait::named("sdk-session-heartbeat");
const BACKOFF: Wait = Wait::named("sdk-reattach-backoff");

fn poll_once<F: Future + Unpin>(work: &mut F) -> Poll<F::Output> {
    Pin::new(work).poll(&mut Context::from_waker(Waker::noop()))
}

fn at(seconds: u64) -> Moment {
    Moment::after_start(Duration::from_secs(seconds))
}

fn counted(name: &str, count: u64) -> std::collections::BTreeMap<String, u64> {
    std::iter::once((name.to_owned(), count)).collect()
}

#[test]
fn a_wait_is_not_registered_before_it_is_first_polled() {
    let clock = ManualClock::new();
    let _unpolled = clock.sleep_until(HEARTBEAT, at(5));
    assert_eq!(clock.waits().began, std::collections::BTreeMap::new());
    assert_eq!(clock.waits().asleep, std::collections::BTreeMap::new());
}

#[test]
fn a_polled_wait_is_asleep_and_has_begun_until_the_clock_reaches_it() {
    let clock = ManualClock::new();
    let mut sleep = clock.sleep_until(HEARTBEAT, at(5));
    assert_eq!(poll_once(&mut sleep), Poll::Pending);
    assert_eq!(clock.waits().asleep, counted("sdk-session-heartbeat", 1));
    assert_eq!(clock.waits().began, counted("sdk-session-heartbeat", 1));

    clock.advance(Duration::from_secs(4));
    assert_eq!(poll_once(&mut sleep), Poll::Pending);

    clock.advance(Duration::from_secs(1));
    assert_eq!(poll_once(&mut sleep), Poll::Ready(()));
    assert_eq!(clock.waits().asleep, std::collections::BTreeMap::new());
    assert_eq!(clock.waits().ended, counted("sdk-session-heartbeat", 1));
}

#[test]
fn a_wait_that_is_due_when_first_polled_begins_and_ends_and_is_never_asleep() {
    let clock = ManualClock::new();
    let mut sleep = clock.sleep_until(BACKOFF, at(0));
    assert_eq!(poll_once(&mut sleep), Poll::Ready(()));
    let waits = clock.waits();
    assert_eq!(waits.began, counted("sdk-reattach-backoff", 1));
    assert_eq!(waits.ended, counted("sdk-reattach-backoff", 1));
    assert_eq!(waits.asleep, std::collections::BTreeMap::new());
}

#[test]
fn a_dropped_wait_is_no_longer_asleep_and_did_not_end() {
    let clock = ManualClock::new();
    let mut sleep = clock.sleep_until(HEARTBEAT, at(5));
    assert_eq!(poll_once(&mut sleep), Poll::Pending);
    drop(sleep);
    assert_eq!(clock.waits().asleep, std::collections::BTreeMap::new());
    assert_eq!(clock.waits().ended, std::collections::BTreeMap::new());
}

#[test]
fn the_reading_and_the_wall_follow_the_advance() {
    let clock = ManualClock::new();
    let wall = clock.wall();
    assert_eq!(clock.now(), Moment::START);
    clock.advance(Duration::from_secs(7));
    assert_eq!(clock.now(), at(7));
    assert_eq!(clock.elapsed(), Duration::from_secs(7));
    assert_eq!(
        clock.wall().duration_since(wall).unwrap(),
        Duration::from_secs(7)
    );
}

#[tokio::test]
async fn settled_completes_once_enough_waits_are_asleep() {
    let clock = ManualClock::new();
    let mut sleep = clock.sleep_until(HEARTBEAT, at(5));
    let mut settling = Box::pin(clock.settled("sdk-session-heartbeat", 1));
    assert_eq!(poll_once(&mut settling), Poll::Pending);
    assert_eq!(poll_once(&mut sleep), Poll::Pending);
    tokio::time::timeout(Duration::from_secs(60), settling)
        .await
        .unwrap();
}

#[tokio::test]
async fn settled_completes_for_a_wait_of_no_time_that_began_since_the_last_advance() {
    let clock = ManualClock::new();
    let mut settling = Box::pin(clock.settled("sdk-reattach-backoff", 1));
    assert_eq!(poll_once(&mut settling), Poll::Pending);
    let mut sleep = clock.sleep_until(BACKOFF, at(0));
    assert_eq!(poll_once(&mut sleep), Poll::Ready(()));
    tokio::time::timeout(Duration::from_secs(60), settling)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_wait_that_ended_before_the_last_advance_does_not_settle_the_next_question() {
    let clock = ManualClock::new();
    let mut sleep = clock.sleep_until(BACKOFF, at(0));
    assert_eq!(poll_once(&mut sleep), Poll::Ready(()));
    clock.advance(Duration::from_secs(1));

    let mut settling = Box::pin(clock.settled("sdk-reattach-backoff", 1));
    assert_eq!(poll_once(&mut settling), Poll::Pending);
}

#[test]
fn the_wall_starts_at_a_time_a_scenario_can_name_and_moves_with_the_advance() {
    let clock = ManualClock::new();
    let start = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_893_456_000);
    assert_eq!(clock.wall(), start);
    clock.advance(Duration::from_secs(30));
    assert_eq!(clock.wall(), start + Duration::from_secs(30));
}
