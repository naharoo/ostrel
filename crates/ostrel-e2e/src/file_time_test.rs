use super::*;

use ostrel_sdk::Wait;

use std::path::PathBuf;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use ostrel_core::armed_waits::Waits;

use crate::armed_loops::{Answer, WaitSeen, wait_seen};

fn clock_file() -> PathBuf {
    std::env::temp_dir().join(format!("ostrel-e2e-file-time-{}", uuid::Uuid::now_v7()))
}

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

fn poll<F: Future<Output = ()>>(future: &mut std::pin::Pin<&mut F>) -> Poll<()> {
    future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
}

#[test]
fn the_time_counts_what_the_clock_was_moved_by_from_its_start() {
    let clock = Arc::new(FileClock::new(clock_file()).expect("a clock with no file"));
    let time = FileTime::new(Arc::clone(&clock));
    assert_eq!(time.now(), Moment::START);

    clock.adopt(secs(90)).expect("a move");

    assert_eq!(time.now(), Moment::after_start(secs(90)));
}

#[test]
fn the_wall_time_is_the_time_the_clock_reads() {
    let clock = Arc::new(FileClock::new(clock_file()).expect("a clock with no file"));
    let time = FileTime::new(Arc::clone(&clock));
    let before = time.wall();

    clock.adopt(secs(90)).expect("a move");

    assert_eq!(time.wall().duration_since(before).expect("later"), secs(90));
}

#[test]
fn a_wait_is_announced_asleep_under_its_name_until_the_clock_reaches_it_and_not_before_it_is_polled()
 {
    let name = Wait::named("sdk-file-time-test-wait");
    let clock = Arc::new(FileClock::new(clock_file()).expect("a clock with no file"));
    let time = FileTime::new(Arc::clone(&clock));
    let mut sleep = time.sleep_until(name, Moment::after_start(secs(10)));
    let mut sleep = pin!(sleep.as_mut());
    let asleep = || {
        Waits::process()
            .snapshot()
            .iter()
            .filter(|(slot, armed)| slot.label == name.as_str() && armed.asleep)
            .count()
    };
    assert_eq!(
        asleep(),
        0,
        "nothing is announced before the wait is polled"
    );

    assert_eq!(poll(&mut sleep), Poll::Pending);
    assert_eq!(asleep(), 1);
    clock
        .adopt(secs(10).saturating_sub(Duration::from_micros(1)))
        .expect("a move");
    assert_eq!(poll(&mut sleep), Poll::Pending);
    assert_eq!(asleep(), 1);
    clock.adopt(secs(10)).expect("a move");
    assert_eq!(poll(&mut sleep), Poll::Ready(()));
    assert_eq!(asleep(), 0);
}

#[test]
fn a_wait_no_time_is_far_enough_ahead_for_never_ends() {
    let clock = Arc::new(FileClock::new(clock_file()).expect("a clock with no file"));
    let time = FileTime::new(clock);
    let mut sleep = time.sleep_until(
        Wait::named("sdk-far"),
        Moment::after_start(Duration::from_micros(u64::MAX)),
    );
    let mut sleep = pin!(sleep.as_mut());

    assert_eq!(poll(&mut sleep), Poll::Pending);
}

#[test]
fn a_wait_that_ran_to_its_end_is_counted_as_begun_and_as_ended_and_one_that_was_dropped_only_as_begun()
 {
    let name = Wait::named("sdk-file-time-tally-wait");
    let clock = Arc::new(FileClock::new(clock_file()).expect("a clock with no file"));
    let time = FileTime::new(Arc::clone(&clock));
    let tallies = |what: &str| {
        Waits::process()
            .tallies()
            .get(&wait_tally(name, what))
            .copied()
            .unwrap_or(0)
    };
    {
        let mut dropped = time.sleep_until(name, Moment::after_start(secs(50)));
        let mut dropped = pin!(dropped.as_mut());
        assert_eq!(poll(&mut dropped), Poll::Pending);
    }
    let mut ended = time.sleep_until(name, Moment::after_start(secs(10)));
    let mut ended = pin!(ended.as_mut());
    assert_eq!(poll(&mut ended), Poll::Pending);
    assert_eq!((tallies(STARTED), tallies(ENDED)), (2, 0));

    clock.adopt(secs(10)).expect("a move");
    assert_eq!(poll(&mut ended), Poll::Ready(()));

    assert_eq!((tallies(STARTED), tallies(ENDED)), (2, 1));
}

#[test]
fn a_wait_for_a_moment_that_has_passed_is_counted_as_begun_and_ended_without_being_asleep() {
    let name = Wait::named("sdk-file-time-zero-wait");
    let clock = Arc::new(FileClock::new(clock_file()).expect("a clock with no file"));
    let time = FileTime::new(Arc::clone(&clock));
    let mut sleep = time.sleep_until(name, Moment::START);
    let mut sleep = pin!(sleep.as_mut());

    assert_eq!(poll(&mut sleep), Poll::Ready(()));

    assert_eq!(
        wait_seen(
            &Answer {
                loops: Waits::process().snapshot(),
                tallies: Waits::process().tallies()
            },
            name
        ),
        WaitSeen {
            started: 1,
            ended: 1,
            asleep: 0
        }
    );
}
