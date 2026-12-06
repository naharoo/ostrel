use std::time::Duration;

use ostrel_backend::types::CallState;
use ostrel_proto::identifiers::{CallId, OpId, Ts};
use ostrel_proto::ostrel::gateway::v1::{BranchResult, Executed, Outcome, OutcomeCode};

use super::*;
use crate::attachments::attachment::Attachment;
use crate::attachments::lookup::{Found, InProgress};

const NOW_MICROS: i64 = 1_800_000_000_000_000;
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_secs(1);

fn ts(micros: i64) -> Ts {
    Ts::try_from(micros).expect("the test instant is valid")
}

fn now() -> Ts {
    ts(NOW_MICROS)
}

fn call_deadline() -> Ts {
    ts(NOW_MICROS + 30_000_000)
}

/// A running call whose deadline is 30 s from the test's `now`.
fn running(pending_outcome: Option<Outcome>) -> Found {
    Found::InProgress {
        op: op_id(),
        progress: InProgress {
            state: CallState::Running,
            deadline: call_deadline(),
            timeout: CALL_TIMEOUT,
            cancel_requested: pending_outcome.is_some(),
            progress: None,
            pending_outcome,
            pending_branches: Vec::new(),
        },
    }
}

fn op_id() -> OpId {
    "acme.orders.v1.Orders/Create".parse().expect("an op id")
}

fn cancelled() -> Outcome {
    Outcome {
        code: OutcomeCode::Cancelled.into(),
        executed: Executed::Unknown.into(),
        ..Outcome::default()
    }
}

/// The attachment of the caller the call was admitted for: its deadline is the call's own.
fn of_the_caller() -> Attachment {
    Attachment::new(CallId::generate(), call_deadline())
}

#[test]
fn an_attachment_waits_while_its_call_is_in_progress() {
    let step = step(&running(None), &of_the_caller(), now(), POLL_INTERVAL);

    assert_eq!(
        step,
        Step::Poll {
            after: POLL_INTERVAL
        }
    );
}

#[test]
fn an_attachment_reads_its_call_again_no_later_than_its_own_deadline() {
    let attachment = Attachment::new(CallId::generate(), ts(NOW_MICROS + 400_000));

    let step = step(&running(None), &attachment, now(), POLL_INTERVAL);

    assert_eq!(
        step,
        Step::Poll {
            after: Duration::from_millis(400)
        },
        "an attachment that runs out before the next poll reads at its own deadline instead"
    );
}

#[test]
fn an_attachment_takes_the_outcome_its_call_already_decided() {
    let step = step(
        &running(Some(cancelled())),
        &of_the_caller(),
        now(),
        POLL_INTERVAL,
    );

    assert_eq!(
        step,
        Step::Decided {
            outcome: cancelled(),
            branches: Vec::new()
        },
        "a party waiting on a cancelled call stops waiting for the handler to stop"
    );
}

#[test]
fn an_attachment_of_a_terminal_call_takes_its_final_outcome() {
    let outcome = Outcome {
        code: OutcomeCode::Ok.into(),
        executed: Executed::Yes.into(),
        ..Outcome::default()
    };

    let step = step(
        &Found::Completed {
            op: op_id(),
            outcome: outcome.clone(),
            cancel_requested: false,
        },
        &of_the_caller(),
        now(),
        POLL_INTERVAL,
    );

    assert_eq!(step, Step::Completed(outcome));
}

#[test]
fn an_attachment_that_ran_out_of_its_own_time_gives_up_alone() {
    let attachment = Attachment::new(CallId::generate(), ts(NOW_MICROS + 5_000_000));

    let step = step(
        &running(None),
        &attachment,
        ts(NOW_MICROS + 5_000_000),
        POLL_INTERVAL,
    );

    assert_eq!(
        step,
        Step::GaveUp,
        "the call keeps running; only this party stops waiting"
    );
}

#[test]
fn an_attachment_at_the_call_deadline_makes_the_transition_itself() {
    let step = step(
        &running(None),
        &of_the_caller(),
        call_deadline(),
        POLL_INTERVAL,
    );

    assert_eq!(
        step,
        Step::ReachDeadline,
        "the attachment's timer is at the call deadline, so it need not wait for a reaper"
    );
}

#[test]
fn an_attachment_past_the_call_deadline_makes_the_transition_before_giving_up() {
    let attachment = Attachment::new(CallId::generate(), ts(NOW_MICROS + 5_000_000));

    let step = step(
        &running(None),
        &attachment,
        ts(NOW_MICROS + 30_000_001),
        POLL_INTERVAL,
    );

    assert_eq!(
        step,
        Step::ReachDeadline,
        "whichever node notices the call deadline first makes the call's own end prompt"
    );
}

#[test]
fn an_attachment_takes_a_decided_outcome_before_making_the_deadline_transition() {
    let step = step(
        &running(Some(cancelled())),
        &of_the_caller(),
        call_deadline(),
        POLL_INTERVAL,
    );

    assert_eq!(
        step,
        Step::Decided {
            outcome: cancelled(),
            branches: Vec::new()
        },
        "the first outcome decided for the call is the one every party gets"
    );
}

#[test]
fn an_attachment_takes_the_outcome_and_the_branches_a_broadcast_already_decided() {
    let branches = vec![BranchResult {
        group: "east".to_owned(),
        outcome: Some(cancelled()),
        payload: b"east".to_vec(),
    }];
    let found = Found::InProgress {
        op: op_id(),
        progress: InProgress {
            state: CallState::Running,
            deadline: call_deadline(),
            timeout: CALL_TIMEOUT,
            cancel_requested: false,
            progress: None,
            pending_outcome: Some(cancelled()),
            pending_branches: branches.clone(),
        },
    };

    let step = step(&found, &of_the_caller(), now(), POLL_INTERVAL);

    assert_eq!(
        step,
        Step::Decided {
            outcome: cancelled(),
            branches
        }
    );
}

fn stopped_by(code: OutcomeCode, detail_code: &str) -> Outcome {
    Outcome {
        code: code.into(),
        executed: Executed::Unknown.into(),
        detail_code: detail_code.to_owned(),
        ..Outcome::default()
    }
}

#[test]
fn an_attachment_keeps_waiting_for_the_attempt_a_timer_stopped() {
    let timers = [
        stopped_by(OutcomeCode::DeadlineExceeded, "ATTEMPT_TIMEOUT"),
        stopped_by(OutcomeCode::ResponderFailed, "PROGRESS_TIMEOUT"),
    ];

    let steps = timers.map(|timer| {
        step(
            &running(Some(timer)),
            &of_the_caller(),
            now(),
            POLL_INTERVAL,
        )
    });

    assert_eq!(
        steps,
        [
            Step::Poll {
                after: POLL_INTERVAL
            },
            Step::Poll {
                after: POLL_INTERVAL
            },
        ],
        "the handler may still answer, and its answer is the outcome of the call"
    );
}

#[test]
fn an_attachment_takes_the_outcome_a_timer_decided_once_the_call_deadline_is_reached() {
    let timer = stopped_by(OutcomeCode::ResponderFailed, "PROGRESS_TIMEOUT");

    let step = step(
        &running(Some(timer.clone())),
        &of_the_caller(),
        call_deadline(),
        POLL_INTERVAL,
    );

    assert_eq!(
        step,
        Step::Decided {
            outcome: timer,
            branches: Vec::new()
        }
    );
}

#[test]
fn an_attachment_takes_the_outcome_of_a_call_deadline_at_once() {
    let deadline = stopped_by(OutcomeCode::DeadlineExceeded, "");

    let step = step(
        &running(Some(deadline.clone())),
        &of_the_caller(),
        now(),
        POLL_INTERVAL,
    );

    assert_eq!(
        step,
        Step::Decided {
            outcome: deadline,
            branches: Vec::new()
        }
    );
}

#[test]
fn an_attachment_keeps_waiting_for_every_pending_outcome_but_a_cancel_and_the_call_deadline() {
    let pending = [
        stopped_by(OutcomeCode::NoResponders, ""),
        stopped_by(OutcomeCode::Overloaded, ""),
        stopped_by(OutcomeCode::ResponderFailed, ""),
        stopped_by(OutcomeCode::ResponderLost, ""),
        stopped_by(OutcomeCode::ResponderFailed, "ATTEMPT_TIMEOUT"),
        stopped_by(OutcomeCode::DeadlineExceeded, "PROGRESS_TIMEOUT"),
    ];

    for outcome in pending {
        let step = step(
            &running(Some(outcome.clone())),
            &of_the_caller(),
            now(),
            POLL_INTERVAL,
        );

        assert_eq!(
            step,
            Step::Poll {
                after: POLL_INTERVAL
            },
            "{outcome:?}"
        );
    }
}

#[test]
fn an_attachment_takes_a_decided_broadcast_outcome_whatever_it_is() {
    let decided = stopped_by(OutcomeCode::NoResponders, "");
    let found = Found::InProgress {
        op: op_id(),
        progress: InProgress {
            state: CallState::Completed,
            deadline: call_deadline(),
            timeout: CALL_TIMEOUT,
            cancel_requested: false,
            progress: None,
            pending_outcome: Some(decided.clone()),
            pending_branches: Vec::new(),
        },
    };

    let step = step(&found, &of_the_caller(), now(), POLL_INTERVAL);

    assert_eq!(
        step,
        Step::Decided {
            outcome: decided,
            branches: Vec::new()
        }
    );
}
