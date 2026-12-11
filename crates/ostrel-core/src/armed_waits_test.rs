use std::collections::BTreeMap;
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_backend::{Clock, ManualClock, instant_after, wait_on};
use ostrel_proto::identifiers::Ts;

use super::*;

const WAIT: Duration = Duration::from_secs(10);

fn clock() -> ManualClock {
    ManualClock::new(Ts::UNIX_EPOCH)
}

fn poll<F: Future>(future: std::pin::Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

fn armed(generation: u64, asleep: bool) -> Armed {
    Armed { generation, asleep }
}

#[test]
fn a_wait_nobody_polled_is_not_announced() {
    let waits = Waits::new();
    let clock = clock();
    let _wait = pin!(waits.announced("loop", wait_on(&clock, WAIT)));

    assert_eq!(waits.snapshot(), BTreeMap::new());
}

#[test]
fn a_wait_registered_with_the_clock_is_asleep_at_its_first_generation() {
    let waits = Waits::new();
    let clock = clock();
    let mut wait = pin!(waits.announced("loop", wait_on(&clock, WAIT)));

    assert_eq!(poll(wait.as_mut()), Poll::Pending);

    assert_eq!(
        waits.snapshot(),
        BTreeMap::from([("loop".to_owned(), armed(1, true))])
    );
    assert_eq!(clock.sleepers(), 1);
}

#[test]
fn the_clock_reaching_the_wait_ends_the_sleep_before_the_loop_runs_again() {
    let waits = Waits::new();
    let clock = clock();
    let mut wait = pin!(waits.announced("loop", wait_on(&clock, WAIT)));
    assert_eq!(poll(wait.as_mut()), Poll::Pending);

    clock.advance(WAIT).unwrap();

    assert_eq!(
        waits.snapshot(),
        BTreeMap::from([("loop".to_owned(), armed(1, false))]),
        "a harness that read the loop as asleep after the move would move the clock again before the loop read it"
    );
    assert_eq!(poll(wait.as_mut()), Poll::Ready(()));
}

#[test]
fn a_clock_that_stops_short_of_the_wait_leaves_the_loop_asleep() {
    let waits = Waits::new();
    let clock = clock();
    let mut wait = pin!(waits.announced("loop", wait_on(&clock, WAIT)));
    assert_eq!(poll(wait.as_mut()), Poll::Pending);

    clock
        .advance(WAIT.checked_sub(Duration::from_micros(1)).unwrap())
        .unwrap();

    assert_eq!(
        waits.snapshot(),
        BTreeMap::from([("loop".to_owned(), armed(1, true))])
    );
}

#[test]
fn the_next_wait_of_a_label_is_its_next_generation() {
    let waits = Waits::new();
    let clock = clock();
    {
        let mut first = pin!(waits.announced("loop", wait_on(&clock, WAIT)));
        assert_eq!(poll(first.as_mut()), Poll::Pending);
        clock.advance(WAIT).unwrap();
        assert_eq!(poll(first.as_mut()), Poll::Ready(()));
    }
    let mut second = pin!(waits.announced("loop", wait_on(&clock, WAIT)));
    assert_eq!(poll(second.as_mut()), Poll::Pending);

    assert_eq!(
        waits.snapshot(),
        BTreeMap::from([("loop".to_owned(), armed(2, true))])
    );
}

#[test]
fn a_wait_the_clock_reached_already_never_sleeps() {
    let waits = Waits::new();
    let clock = clock();
    let mut wait = pin!(waits.announced("loop", wait_on(&clock, Duration::ZERO)));

    assert_eq!(poll(wait.as_mut()), Poll::Ready(()));

    assert_eq!(waits.snapshot(), BTreeMap::new());
}

#[test]
fn a_wait_dropped_before_the_clock_reached_it_is_not_asleep() {
    let waits = Waits::new();
    let clock = clock();
    {
        let mut wait = pin!(waits.announced("loop", wait_on(&clock, WAIT)));
        assert_eq!(poll(wait.as_mut()), Poll::Pending);
    }

    assert_eq!(
        waits.snapshot(),
        BTreeMap::from([("loop".to_owned(), armed(1, false))])
    );
}

/// Registers a sleep with the clock and moves the clock past it before it answers pending, as a move that
/// lands between the registering of a wait and its being announced does.
struct MovedWhileRegistering<'a> {
    clock: &'a ManualClock,
    until: Ts,
    sleep: Option<ostrel_backend::Sleep<'a>>,
}

impl Future for MovedWhileRegistering<'_> {
    type Output = ();

    #[expect(clippy::unwrap_used, reason = "a test double that only runs in a test")]
    fn poll(mut self: std::pin::Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        let (clock, until) = (self.clock, self.until);
        let registered = self.sleep.is_some();
        let sleep = self.sleep.get_or_insert_with(|| clock.sleep_until(until));
        let polled = sleep.as_mut().poll(context);
        if !registered {
            clock.set(until).unwrap();
            return Poll::Pending;
        }
        polled
    }
}

#[test]
fn a_move_between_registering_the_wait_and_announcing_it_leaves_the_loop_not_asleep() {
    let waits = Waits::new();
    let clock = clock();
    let mut wait = pin!(waits.announced(
        "loop",
        MovedWhileRegistering {
            clock: &clock,
            until: instant_after(clock.now(), WAIT).unwrap(),
            sleep: None
        }
    ));

    assert_eq!(poll(wait.as_mut()), Poll::Pending);

    assert_eq!(
        waits.snapshot(),
        BTreeMap::from([("loop".to_owned(), armed(1, false))]),
        "the clock reached the wait before it was announced, so announcing it asleep would be false"
    );
    assert_eq!(poll(wait.as_mut()), Poll::Ready(()));
}

#[test]
fn loops_of_different_labels_are_announced_apart() {
    let waits = Waits::new();
    let clock = clock();
    let mut one = pin!(waits.announced("one", wait_on(&clock, WAIT)));
    let mut other = pin!(waits.announced("other", wait_on(&clock, WAIT * 2)));
    assert_eq!(poll(one.as_mut()), Poll::Pending);
    assert_eq!(poll(other.as_mut()), Poll::Pending);

    clock.advance(WAIT).unwrap();

    assert_eq!(
        waits.snapshot(),
        BTreeMap::from([
            ("one".to_owned(), armed(1, false)),
            ("other".to_owned(), armed(1, true)),
        ])
    );
}

#[test]
fn the_label_of_a_reaper_names_its_kind() {
    assert_eq!(
        reaper_label(ExpiryKind::AttemptLease).to_string(),
        "reaper:attempt_lease"
    );
    assert_eq!(reaper_label(ExpiryKind::Wait).to_string(), "reaper:wait");
}

#[test]
fn the_wait_of_the_process_is_announced_in_its_own_set() {
    let clock = clock();
    let label = "armed_waits_test_process_wait";
    let mut wait = pin!(announced(&label, wait_on(&clock, WAIT)));
    assert_eq!(poll(wait.as_mut()), Poll::Pending);

    assert_eq!(
        Waits::process().snapshot().get(label).copied(),
        Some(armed(1, true))
    );
}

#[test]
fn the_label_of_an_instance_names_its_kind_and_its_id() {
    assert_eq!(instance_label("keepalive", &"call-7"), "keepalive:call-7");
}

#[test]
fn an_instance_is_live_and_awake_before_its_loop_sleeps() {
    let waits = Waits::new();

    let _instance = waits.instance("keepalive:a");

    assert_eq!(
        waits.snapshot(),
        BTreeMap::from([("keepalive:a".to_owned(), armed(0, false))])
    );
}

#[test]
fn an_instance_that_ends_leaves_no_entry_whatever_it_slept_through() {
    let waits = Waits::new();
    let clock = clock();
    {
        let _instance = waits.instance("keepalive:a");
        let mut first = pin!(waits.announced("keepalive:a", wait_on(&clock, WAIT)));
        assert_eq!(poll(first.as_mut()), Poll::Pending);
        clock.advance(WAIT).unwrap();
        assert_eq!(poll(first.as_mut()), Poll::Ready(()));
        let mut second = pin!(waits.announced("keepalive:a", wait_on(&clock, WAIT)));
        assert_eq!(poll(second.as_mut()), Poll::Pending);
    }

    assert_eq!(waits.snapshot(), BTreeMap::new());
}

#[test]
fn of_two_instances_the_one_dropped_mid_sleep_leaves_the_other_asleep() {
    let waits = Waits::new();
    let clock = clock();
    let _other = waits.instance("keepalive:b");
    let mut other = pin!(waits.announced("keepalive:b", wait_on(&clock, WAIT)));
    assert_eq!(poll(other.as_mut()), Poll::Pending);
    {
        let _dropped = waits.instance("keepalive:a");
        let mut dropped = pin!(waits.announced("keepalive:a", wait_on(&clock, WAIT)));
        assert_eq!(poll(dropped.as_mut()), Poll::Pending);
    }

    assert_eq!(
        waits.snapshot(),
        BTreeMap::from([("keepalive:b".to_owned(), armed(1, true))])
    );
}

#[test]
fn of_two_live_instances_of_one_label_the_one_that_ends_leaves_the_other_asleep() {
    let waits = Waits::new();
    let clock = clock();
    let _first = waits.instance("keepalive:a");
    let mut first = pin!(waits.announced("keepalive:a", wait_on(&clock, WAIT)));
    assert_eq!(poll(first.as_mut()), Poll::Pending);
    {
        let _duplicate = waits.instance("keepalive:a");
    }

    assert_eq!(
        waits.snapshot(),
        BTreeMap::from([("keepalive:a".to_owned(), armed(1, true))]),
        "the duplicate that ended took the entry of the instance that still sleeps"
    );
}

#[test]
fn of_two_instances_one_awake_while_the_other_sleeps_each_reads_its_own_state() {
    let waits = Waits::new();
    let clock = clock();
    let _one = waits.instance("keepalive:a");
    let _other = waits.instance("keepalive:b");
    let mut other = pin!(waits.announced("keepalive:b", wait_on(&clock, WAIT)));
    assert_eq!(poll(other.as_mut()), Poll::Pending);

    assert_eq!(
        waits.snapshot(),
        BTreeMap::from([
            ("keepalive:a".to_owned(), armed(0, false)),
            ("keepalive:b".to_owned(), armed(1, true)),
        ])
    );
}

#[test]
fn an_instance_of_the_process_is_live_until_it_is_dropped() {
    let label = "armed_waits_test_process_instance";
    let instance = instance(&label);

    assert_eq!(
        Waits::process().snapshot().get(label).copied(),
        Some(armed(0, false))
    );
    drop(instance);
    assert_eq!(Waits::process().snapshot().get(label).copied(), None);
}
