use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super::*;

/// A gate on a clock the test moves.
struct Rig {
    clock: Arc<AtomicU64>,
    confirmation: BackendConfirmation,
}

impl Rig {
    fn new() -> Self {
        let clock = Arc::new(AtomicU64::new(0));
        let reading = Arc::clone(&clock);
        let confirmation = BackendConfirmation::new(Arc::new(move || {
            Duration::from_micros(reading.load(Ordering::SeqCst))
        }));
        Self {
            clock,
            confirmation,
        }
    }

    fn pass(&self, by: Duration) {
        self.clock.fetch_add(
            u64::try_from(by.as_micros()).expect("the span fits"),
            Ordering::SeqCst,
        );
    }

    fn opened(&self) {
        for _ in 0..UNCONFIRMED_ATTEMPTS_TO_OPEN {
            self.confirmation.unconfirmed();
        }
    }
}

#[test]
fn a_gate_that_has_heard_nothing_admits_every_admission() {
    let rig = Rig::new();

    assert!((0..100).all(|_| rig.confirmation.admits()));
}

#[test]
fn consecutive_unconfirmed_attempts_open_it_at_the_threshold_and_not_before() {
    let rig = Rig::new();

    for _ in 1..UNCONFIRMED_ATTEMPTS_TO_OPEN {
        rig.confirmation.unconfirmed();
        assert!(rig.confirmation.admits(), "it opened too early");
    }
    rig.confirmation.unconfirmed();

    assert!(!rig.confirmation.admits());
}

#[test]
fn a_confirmed_attempt_between_unconfirmed_ones_resets_the_count() {
    let rig = Rig::new();

    for _ in 0..UNCONFIRMED_ATTEMPTS_TO_OPEN - 1 {
        rig.confirmation.unconfirmed();
    }
    rig.confirmation.confirmed();
    for _ in 0..UNCONFIRMED_ATTEMPTS_TO_OPEN - 1 {
        rig.confirmation.unconfirmed();
    }

    assert!(rig.confirmation.admits());
}

#[test]
fn while_open_one_admission_in_the_interval_is_sent_and_the_rest_are_not() {
    let rig = Rig::new();
    rig.opened();
    rig.pass(PROBE_INTERVAL);

    let sent = (0..10).filter(|_| rig.confirmation.admits()).count();

    assert_eq!(sent, 1);
}

#[test]
fn an_open_gate_does_not_send_one_before_the_interval_ran_out() {
    let rig = Rig::new();
    rig.opened();
    rig.pass(PROBE_INTERVAL.saturating_sub(Duration::from_micros(1)));

    assert!(!rig.confirmation.admits());
}

#[test]
fn a_confirmed_probe_closes_it() {
    let rig = Rig::new();
    rig.opened();
    rig.pass(PROBE_INTERVAL);
    assert!(rig.confirmation.admits());

    rig.confirmation.confirmed();

    assert!((0..10).all(|_| rig.confirmation.admits()));
}

#[test]
fn an_unconfirmed_probe_keeps_it_open_and_the_next_probe_is_an_interval_later() {
    let rig = Rig::new();
    rig.opened();
    rig.pass(PROBE_INTERVAL);
    assert!(rig.confirmation.admits());

    rig.confirmation.unconfirmed();

    assert!(!rig.confirmation.admits());
    rig.pass(PROBE_INTERVAL);
    assert!(rig.confirmation.admits());
    assert!(!rig.confirmation.admits());
}

#[test]
fn it_closes_again_after_closing_and_needs_the_threshold_again_to_reopen() {
    let rig = Rig::new();
    rig.opened();
    rig.pass(PROBE_INTERVAL);
    assert!(rig.confirmation.admits());
    rig.confirmation.confirmed();

    for _ in 1..UNCONFIRMED_ATTEMPTS_TO_OPEN {
        rig.confirmation.unconfirmed();
    }

    assert!(rig.confirmation.admits());
}

#[test]
fn an_open_gate_lets_one_probe_through_every_interval_for_as_long_as_traffic_arrives() {
    let rig = Rig::new();
    rig.opened();

    for _ in 0..50 {
        rig.pass(PROBE_INTERVAL);
        assert!(rig.confirmation.admits(), "no probe was let through");
        rig.confirmation.unconfirmed();
        assert!(!rig.confirmation.admits(), "a second probe was let through");
    }
}

#[test]
fn an_open_gate_that_saw_no_traffic_for_a_long_time_sends_the_first_admission_that_arrives() {
    let rig = Rig::new();
    rig.opened();

    rig.pass(Duration::from_hours(24));

    assert!(rig.confirmation.admits());
}

#[test]
fn clones_share_what_the_gate_knows() {
    let rig = Rig::new();
    let clone = rig.confirmation.clone();

    for _ in 0..UNCONFIRMED_ATTEMPTS_TO_OPEN {
        clone.unconfirmed();
    }

    assert!(!rig.confirmation.admits());
}
