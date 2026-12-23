use std::time::Duration;

use ostrel_backend::types::CallState;
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{BranchResult, Executed, Outcome, OutcomeCode};
use ostrel_values::Ts;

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

/// The attempts the running call of these tests has made, which an attachment that gives up reports.
const ATTEMPTS_MADE: u32 = 3;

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
            cancel_requested: false,
            progress: None,
            pending_outcome,
            pending_branches: Vec::new(),
            attempts: ATTEMPTS_MADE,
        },
    }
}

/// A running call whose caller asked for a cancel, with the outcome it holds meanwhile.
fn cancelled_running(pending_outcome: Option<Outcome>) -> Found {
    let Found::InProgress { op, progress } = running(pending_outcome) else {
        unreachable!("a running call is in progress")
    };
    Found::InProgress {
        op,
        progress: InProgress {
            cancel_requested: true,
            ..progress
        },
    }
}

/// The attachment of a party that joined the call late, whose own deadline is `after` the call's.
fn outliving_the_call_by(after: Duration) -> Attachment {
    Attachment::new(
        CallId::generate(),
        ts(NOW_MICROS + 30_000_000 + i64::try_from(after.as_micros()).expect("fits")),
    )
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
        Step::GaveUp {
            attempts: ATTEMPTS_MADE
        },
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
            attempts: ATTEMPTS_MADE,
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

const DEADLINE: fn() -> Outcome = || stopped_by(OutcomeCode::DeadlineExceeded, "");

fn timers_and_ends_of_other_attempts() -> [Outcome; 6] {
    [
        stopped_by(OutcomeCode::NoResponders, ""),
        stopped_by(OutcomeCode::Overloaded, ""),
        stopped_by(OutcomeCode::ResponderFailed, ""),
        stopped_by(OutcomeCode::ResponderLost, ""),
        stopped_by(OutcomeCode::ResponderFailed, "ATTEMPT_TIMEOUT"),
        stopped_by(OutcomeCode::DeadlineExceeded, "PROGRESS_TIMEOUT"),
    ]
}

#[test]
fn a_party_whose_deadline_is_the_calls_takes_the_outcome_of_a_call_deadline_at_once() {
    let step = step(
        &running(Some(DEADLINE())),
        &of_the_caller(),
        now(),
        POLL_INTERVAL,
    );

    assert_eq!(
        step,
        Step::Decided {
            outcome: DEADLINE(),
            branches: Vec::new()
        }
    );
}

#[test]
fn a_party_whose_deadline_is_after_the_calls_keeps_waiting_through_the_deadline_stop() {
    let attachment = outliving_the_call_by(Duration::from_secs(50));

    let steps = [
        now(),
        call_deadline(),
        ts(NOW_MICROS + 30_000_001),
        ts(NOW_MICROS + 79_000_000),
    ]
    .map(|at| step(&running(Some(DEADLINE())), &attachment, at, POLL_INTERVAL));

    assert_eq!(
        steps,
        [
            Step::Poll {
                after: POLL_INTERVAL
            },
            Step::Poll {
                after: POLL_INTERVAL
            },
            Step::Poll {
                after: POLL_INTERVAL
            },
            Step::Poll {
                after: POLL_INTERVAL
            },
        ],
        "the stopping attempt may still answer, within the party's own deadline"
    );
}

#[test]
fn a_party_whose_deadline_is_after_the_calls_gives_up_at_its_own_deadline_first() {
    let attachment = outliving_the_call_by(Duration::from_secs(50));
    let own_deadline = ts(NOW_MICROS + 80_000_000);

    let steps = [
        ts(NOW_MICROS + 79_999_999),
        own_deadline,
        ts(NOW_MICROS + 80_000_001),
    ]
    .map(|at| step(&running(Some(DEADLINE())), &attachment, at, POLL_INTERVAL));

    assert_eq!(
        steps,
        [
            Step::Poll {
                after: Duration::from_micros(1)
            },
            Step::GaveUp {
                attempts: ATTEMPTS_MADE
            },
            Step::GaveUp {
                attempts: ATTEMPTS_MADE
            }
        ]
    );
}

#[test]
fn a_party_whose_deadline_is_after_the_calls_takes_the_final_outcome_the_call_ends_with() {
    let attachment = outliving_the_call_by(Duration::from_secs(50));
    let late_ok = Outcome {
        code: OutcomeCode::Ok.into(),
        executed: Executed::Yes.into(),
        ..Outcome::default()
    };
    let found = Found::Completed {
        op: op_id(),
        outcome: late_ok.clone(),
        cancel_requested: false,
    };

    let step = step(
        &found,
        &attachment,
        ts(NOW_MICROS + 31_000_000),
        POLL_INTERVAL,
    );

    assert_eq!(step, Step::Completed(late_ok));
}

#[test]
fn a_party_whose_deadline_is_after_the_calls_makes_the_deadline_transition_when_nothing_is_decided_yet()
 {
    let attachment = outliving_the_call_by(Duration::from_secs(50));

    let step = step(&running(None), &attachment, call_deadline(), POLL_INTERVAL);

    assert_eq!(step, Step::ReachDeadline);
}

#[test]
fn a_party_whose_deadline_is_the_calls_is_answered_the_deadline_where_a_timer_or_another_attempts_end_is_pending()
 {
    for pending in timers_and_ends_of_other_attempts() {
        let steps = [
            ts(NOW_MICROS + 29_999_999),
            call_deadline(),
            ts(NOW_MICROS + 30_000_001),
        ]
        .map(|at| {
            step(
                &running(Some(pending.clone())),
                &of_the_caller(),
                at,
                POLL_INTERVAL,
            )
        });

        assert_eq!(
            steps,
            [
                Step::Poll {
                    after: Duration::from_micros(1)
                },
                Step::GaveUp {
                    attempts: ATTEMPTS_MADE
                },
                Step::GaveUp {
                    attempts: ATTEMPTS_MADE
                }
            ],
            "{pending:?}: the party waits for the handler until the deadline, and is then answered the call deadline's own outcome, not the timer's"
        );
    }
}

#[test]
fn a_party_whose_deadline_is_after_the_calls_keeps_waiting_where_a_timer_or_another_attempts_end_is_pending()
 {
    let attachment = outliving_the_call_by(Duration::from_secs(50));
    for pending in timers_and_ends_of_other_attempts() {
        let steps = [now(), ts(NOW_MICROS + 30_000_001)].map(|at| {
            step(
                &running(Some(pending.clone())),
                &attachment,
                at,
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
                }
            ],
            "{pending:?}"
        );
    }
}

#[test]
fn a_party_whose_deadline_came_before_the_calls_gives_up_alone_whatever_is_pending() {
    let early = Attachment::new(CallId::generate(), ts(NOW_MICROS + 10_000_000));
    for pending in [
        None,
        Some(stopped_by(OutcomeCode::ResponderFailed, "PROGRESS_TIMEOUT")),
    ] {
        let step = step(
            &running(pending.clone()),
            &early,
            ts(NOW_MICROS + 10_000_000),
            POLL_INTERVAL,
        );

        assert_eq!(
            step,
            Step::GaveUp {
                attempts: ATTEMPTS_MADE
            },
            "{pending:?}"
        );
    }
}

#[test]
fn every_party_takes_the_outcome_a_cancelled_call_holds_whatever_it_is_and_whatever_its_own_deadline()
 {
    let parties = [
        of_the_caller(),
        outliving_the_call_by(Duration::from_secs(50)),
        Attachment::new(CallId::generate(), ts(NOW_MICROS + 10_000_000)),
    ];
    for outcome in timers_and_ends_of_other_attempts() {
        for party in &parties {
            let step = step(
                &cancelled_running(Some(outcome.clone())),
                party,
                now(),
                POLL_INTERVAL,
            );

            assert_eq!(
                step,
                Step::Decided {
                    outcome: outcome.clone(),
                    branches: Vec::new()
                },
                "{outcome:?}, party deadline {:?}",
                party.deadline()
            );
        }
    }
}

#[test]
fn a_cancelled_call_that_has_decided_nothing_yet_is_waited_on_like_any_other() {
    let step = step(
        &cancelled_running(None),
        &of_the_caller(),
        now(),
        POLL_INTERVAL,
    );

    assert_eq!(
        step,
        Step::Poll {
            after: POLL_INTERVAL
        }
    );
}

#[test]
fn an_attachment_keeps_waiting_for_every_pending_outcome_but_a_cancel_and_the_call_deadline() {
    for outcome in timers_and_ends_of_other_attempts() {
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
            attempts: ATTEMPTS_MADE,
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

const IDLE_CAP: Duration = Duration::from_secs(30);

/// A running call whose deadline is `seconds` from the test's `now`.
fn running_for(seconds: i64) -> Found {
    let Found::InProgress { op, progress } = running(None) else {
        unreachable!("a running call is in progress")
    };
    Found::InProgress {
        op,
        progress: InProgress {
            deadline: ts(NOW_MICROS + seconds * 1_000_000),
            ..progress
        },
    }
}

fn idle_for(reads: u32, deadline_in_seconds: i64) -> Attachment {
    Attachment::new(
        CallId::generate(),
        ts(NOW_MICROS + deadline_in_seconds * 1_000_000),
    )
    .after_idle_reads(reads)
}

fn polled_after(found: &Found, attachment: &Attachment, poll_interval: Duration) -> Duration {
    match step(found, attachment, now(), poll_interval) {
        Step::Poll { after } => after,
        other @ (Step::Completed(_)
        | Step::Decided { .. }
        | Step::GaveUp { .. }
        | Step::ReachDeadline) => panic!("the attachment is to poll, not {other:?}"),
    }
}

#[test]
fn each_idle_read_doubles_the_poll_up_to_the_cap() {
    let found = running_for(3600);
    let attachment = |reads| idle_for(reads, 3600);

    let spacing: Vec<Duration> = (0..8)
        .map(|reads| polled_after(&found, &attachment(reads), POLL_INTERVAL))
        .collect();

    assert_eq!(
        spacing,
        [1, 2, 4, 8, 16, 30, 30, 30].map(Duration::from_secs)
    );
}

#[test]
fn a_great_number_of_idle_reads_leaves_the_poll_at_the_cap() {
    assert_eq!(
        polled_after(&running_for(3600), &idle_for(u32::MAX, 3600), POLL_INTERVAL),
        IDLE_CAP
    );
}

#[test]
fn an_idle_poll_never_runs_past_the_deadline_of_the_attachment() {
    assert_eq!(
        polled_after(&running_for(3600), &idle_for(4, 3), POLL_INTERVAL),
        Duration::from_secs(3)
    );
}

#[test]
fn an_idle_poll_never_runs_past_the_deadline_of_the_call() {
    assert_eq!(
        polled_after(&running_for(5), &idle_for(4, 3600), POLL_INTERVAL),
        Duration::from_secs(5)
    );
}

#[test]
fn a_call_deadline_nearer_than_the_poll_interval_does_not_shorten_the_poll_below_it() {
    let Found::InProgress { op, progress } = running(None) else {
        unreachable!("a running call is in progress")
    };
    let nearly_due = Found::InProgress {
        op,
        progress: InProgress {
            deadline: ts(NOW_MICROS + 400_000),
            ..progress
        },
    };

    assert_eq!(
        polled_after(&nearly_due, &idle_for(4, 3600), POLL_INTERVAL),
        POLL_INTERVAL
    );
}

#[test]
fn a_poll_interval_beyond_the_cap_is_never_shortened_by_idle_reads() {
    let long = Duration::from_secs(45);

    assert_eq!(
        polled_after(&running_for(3600), &idle_for(3, 3600), long),
        long
    );
}

#[test]
fn an_attachment_that_waits_for_a_pending_outcome_polls_idle_no_later_than_the_call_deadline() {
    let Found::InProgress { op, progress } = running(None) else {
        unreachable!("a running call is in progress")
    };
    let stopping = Found::InProgress {
        op,
        progress: InProgress {
            pending_outcome: Some(Outcome {
                code: OutcomeCode::Unavailable.into(),
                ..Outcome::default()
            }),
            deadline: ts(NOW_MICROS + 6_000_000),
            ..progress
        },
    };

    assert_eq!(
        polled_after(&stopping, &idle_for(4, 3600), POLL_INTERVAL),
        Duration::from_secs(6)
    );
}
