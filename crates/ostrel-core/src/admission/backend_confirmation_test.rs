use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ostrel_auth::user_auth::{REFUSAL_LOG_INTERVAL, RefusalLog};
use ostrel_backend::types::{Admission, DedupRecordState, Made};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_values::Ts;

use super::*;
use crate::admission::admit_retry::ADMIT_TRY_FLOOR;
use crate::quotas::local::ShareUnenforceable;
use crate::test_support::logging;

/// Time enough for an admission to be answered.
const ENOUGH: Duration = Duration::from_secs(30);

/// A confirmation on a clock the test moves.
struct Rig {
    clock: Arc<AtomicU64>,
    confirmation: BackendConfirmation,
}

impl Rig {
    fn new() -> Self {
        let clock = Arc::new(AtomicU64::new(0));
        let reading = Arc::clone(&clock);
        let now: MonotonicNow =
            Arc::new(move || Duration::from_micros(reading.load(Ordering::SeqCst)));
        let confirmation =
            BackendConfirmation::new(Arc::clone(&now), RefusalLog::new(REFUSAL_LOG_INTERVAL, now));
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

    fn admits(&self) -> bool {
        self.confirmation.admits(ENOUGH)
    }
}

fn backend_error(error: BackendError) -> Result<Admission, LocalAdmitError> {
    Err(LocalAdmitError::Backend(error))
}

fn cause() -> Box<dyn std::error::Error + Send + Sync> {
    "the cause".into()
}

/// Every try end that says the Backend answered, whatever the answer.
fn confirmed_ends() -> Vec<(&'static str, Result<Admission, LocalAdmitError>)> {
    vec![
        (
            "admitted",
            Ok(Admission::Admitted {
                call_id: CallId::generate(),
                made: Made::New,
                admitted_at: Ts::UNIX_EPOCH,
                deadline: Ts::UNIX_EPOCH,
            }),
        ),
        (
            "attached",
            Ok(Admission::Attached {
                call_id: CallId::generate(),
                record_state: DedupRecordState::InFlight,
                made: Made::New,
            }),
        ),
        (
            "dedup conflict",
            Ok(Admission::Conflict {
                call_id: CallId::generate(),
                made: Made::New,
            }),
        ),
        (
            "throttled",
            Ok(Admission::Throttled {
                quota: "per-client".to_owned(),
                retry_after: Duration::from_secs(1),
            }),
        ),
        (
            "conflict",
            backend_error(BackendError::Conflict {
                detail: "a conflict".to_owned(),
            }),
        ),
        (
            "invalid",
            backend_error(BackendError::Invalid {
                detail: "invalid".to_owned(),
            }),
        ),
    ]
}

/// Every try end that says nothing of the Backend, but the caller's deadline.
fn silent_ends() -> Vec<(&'static str, Result<Admission, LocalAdmitError>)> {
    vec![
        (
            "not executed",
            backend_error(BackendError::NotExecuted { source: cause() }),
        ),
        (
            "share unenforceable",
            Err(LocalAdmitError::ShareUnenforceable(
                ShareUnenforceable::of_a_quota_burst_beyond_a_year(),
            )),
        ),
    ]
}

fn counts_as_unconfirmed(end: &TryEnd<'_>) -> bool {
    let rig = Rig::new();
    for _ in 0..UNCONFIRMED_ATTEMPTS_TO_OPEN {
        rig.confirmation.observed(end);
    }
    rig.admits() && !rig.admits()
}

fn closes_it(end: &TryEnd<'_>) -> bool {
    let rig = Rig::new();
    rig.opened();
    assert!(rig.admits(), "the first admission probes");
    rig.confirmation.observed(end);
    (0..3).all(|_| rig.admits())
}

fn says_nothing(end: &TryEnd<'_>) -> bool {
    let closed = Rig::new();
    for _ in 0..UNCONFIRMED_ATTEMPTS_TO_OPEN - 1 {
        closed.confirmation.unconfirmed();
    }
    for _ in 0..UNCONFIRMED_ATTEMPTS_TO_OPEN {
        closed.confirmation.observed(end);
    }
    closed.confirmation.unconfirmed();
    let did_not_reset = closed.admits() && !closed.admits();

    let open = Rig::new();
    open.opened();
    assert!(open.admits(), "the first admission probes");
    open.confirmation.observed(end);
    let did_not_close = !open.admits();

    let fresh = Rig::new();
    for _ in 0..UNCONFIRMED_ATTEMPTS_TO_OPEN {
        fresh.confirmation.observed(end);
    }
    let did_not_count = fresh.admits();

    did_not_reset && did_not_close && did_not_count
}

#[test]
fn a_backend_that_may_have_run_the_attempt_is_unconfirmed() {
    for (name, failure) in [
        ("ambiguous", BackendError::Ambiguous { source: cause() }),
        ("internal", BackendError::Internal { source: cause() }),
    ] {
        let answer = backend_error(failure);
        assert!(counts_as_unconfirmed(&TryEnd::Answered(&answer)), "{name}");
    }
}

#[test]
fn every_answer_of_the_backend_confirms_it_and_none_is_unconfirmed() {
    for (name, answer) in confirmed_ends() {
        let end = TryEnd::Answered(&answer);
        assert!(closes_it(&end), "{name} does not close it");
        assert!(!counts_as_unconfirmed(&end), "{name} counts as unconfirmed");
    }
}

#[test]
fn an_attempt_that_provably_did_not_run_and_a_refusal_of_the_node_say_nothing() {
    for (name, answer) in silent_ends() {
        assert!(says_nothing(&TryEnd::Answered(&answer)), "{name}");
    }
}

#[test]
fn an_attempt_the_callers_deadline_ended_says_nothing_of_the_backend() {
    assert!(says_nothing(&TryEnd::DeadlineReached));
}

#[test]
fn a_confirmation_that_has_heard_nothing_admits_every_admission() {
    let rig = Rig::new();

    assert!((0..100).all(|_| rig.admits()));
}

#[test]
fn consecutive_unconfirmed_attempts_open_it_at_the_threshold_and_not_before() {
    let rig = Rig::new();

    for _ in 1..UNCONFIRMED_ATTEMPTS_TO_OPEN {
        rig.confirmation.unconfirmed();
        assert!(rig.admits(), "it opened too early");
    }
    rig.confirmation.unconfirmed();

    assert!(rig.admits(), "the first admission after it opened probes");
    assert!(!rig.admits());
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

    assert!(rig.admits());
    assert!(rig.admits());
}

#[test]
fn the_first_admission_after_it_opened_probes_at_once_and_the_interval_runs_from_that_probe() {
    let rig = Rig::new();
    rig.pass(Duration::from_hours(1));
    rig.opened();

    assert!(rig.admits(), "the opening delayed the first probe");
    rig.pass(PROBE_INTERVAL.saturating_sub(Duration::from_micros(1)));
    assert!(!rig.admits());
    rig.pass(Duration::from_micros(1));
    assert!(rig.admits());
}

#[test]
fn while_open_one_admission_in_the_interval_is_sent_and_the_rest_are_not() {
    let rig = Rig::new();
    rig.opened();
    assert!(rig.admits());
    rig.pass(PROBE_INTERVAL);

    let sent = (0..10).filter(|_| rig.admits()).count();

    assert_eq!(sent, 1);
}

#[test]
fn a_refusing_confirmation_does_not_send_one_before_the_interval_ran_out() {
    let rig = Rig::new();
    rig.opened();
    assert!(rig.admits());
    rig.pass(PROBE_INTERVAL.saturating_sub(Duration::from_micros(1)));

    assert!(!rig.admits());
}

#[test]
fn an_admission_with_less_than_the_try_floor_left_does_not_take_the_probe_slot() {
    let rig = Rig::new();
    rig.opened();

    let doomed = rig
        .confirmation
        .admits(ADMIT_TRY_FLOOR.saturating_sub(Duration::from_micros(1)));

    assert!(!doomed);
    assert!(rig.admits(), "the doomed admission took the probe slot");
}

#[test]
fn an_admission_with_the_try_floor_left_may_probe() {
    let rig = Rig::new();
    rig.opened();

    assert!(rig.confirmation.admits(ADMIT_TRY_FLOOR));
}

#[test]
fn a_closed_confirmation_admits_an_admission_with_little_time_left() {
    let rig = Rig::new();

    assert!(rig.confirmation.admits(Duration::ZERO));
}

#[test]
fn a_confirmed_probe_closes_it() {
    let rig = Rig::new();
    rig.opened();
    assert!(rig.admits());

    rig.confirmation.confirmed();

    assert!((0..10).all(|_| rig.admits()));
}

#[test]
fn an_unconfirmed_probe_keeps_it_refusing_and_the_next_probe_is_an_interval_later() {
    let rig = Rig::new();
    rig.opened();
    assert!(rig.admits());

    rig.confirmation.unconfirmed();

    assert!(!rig.admits());
    rig.pass(PROBE_INTERVAL);
    assert!(rig.admits());
    assert!(!rig.admits());
}

#[test]
fn it_closes_again_after_closing_and_needs_the_threshold_again_to_refuse() {
    let rig = Rig::new();
    rig.opened();
    assert!(rig.admits());
    rig.confirmation.confirmed();

    for _ in 1..UNCONFIRMED_ATTEMPTS_TO_OPEN {
        rig.confirmation.unconfirmed();
    }

    assert!(rig.admits());
    assert!(rig.admits());
}

#[test]
fn a_refusing_confirmation_lets_one_probe_through_every_interval_for_as_long_as_traffic_arrives() {
    let rig = Rig::new();
    rig.opened();

    for _ in 0..50 {
        assert!(rig.admits(), "no probe was let through");
        rig.confirmation.unconfirmed();
        assert!(!rig.admits(), "a second probe was let through");
        rig.pass(PROBE_INTERVAL);
    }
}

#[test]
fn a_refusing_confirmation_that_saw_no_traffic_for_a_long_time_sends_the_first_admission_that_arrives()
 {
    let rig = Rig::new();
    rig.opened();
    assert!(rig.admits());

    rig.pass(Duration::from_hours(24));

    assert!(rig.admits());
}

#[test]
fn clones_share_what_the_confirmation_knows() {
    let rig = Rig::new();
    let clone = rig.confirmation.clone();

    for _ in 0..UNCONFIRMED_ATTEMPTS_TO_OPEN {
        clone.unconfirmed();
    }

    assert!(rig.admits());
    assert!(!rig.admits());
}

const OPENED: &str = "recent admissions went unconfirmed";
const CLOSED: &str = "the Backend confirms admissions again";

#[test]
fn opening_and_closing_are_each_said_in_the_log() {
    let (logs, _logging) = logging();
    let rig = Rig::new();

    rig.opened();
    assert_eq!(logs.lines_with(OPENED).len(), 1);
    rig.pass(REFUSAL_LOG_INTERVAL);
    rig.confirmation.confirmed();

    assert_eq!(logs.lines_with(CLOSED).len(), 1);
}

#[test]
fn a_flapping_backend_is_said_once_in_the_interval_with_the_transitions_it_left_unsaid() {
    let (logs, _logging) = logging();
    let rig = Rig::new();
    rig.opened();
    for _ in 0..9 {
        rig.confirmation.confirmed();
        rig.opened();
    }
    rig.confirmation.confirmed();

    let said = logs.lines_with(OPENED).len() + logs.lines_with(CLOSED).len();
    assert_eq!(said, 1);
    rig.pass(REFUSAL_LOG_INTERVAL);
    rig.opened();

    let said = logs.lines_with(OPENED);
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[1].contains("transitions_not_said=19"), "{said:?}");
}

#[test]
fn an_attempt_that_changes_nothing_says_nothing() {
    let (logs, _logging) = logging();
    let rig = Rig::new();

    rig.confirmation.confirmed();
    rig.opened();
    rig.confirmation.unconfirmed();

    assert_eq!(logs.lines_with(OPENED).len(), 1);
    assert_eq!(logs.lines_with(CLOSED).len(), 0);
}
