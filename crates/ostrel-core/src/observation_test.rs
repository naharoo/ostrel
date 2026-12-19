use ostrel_backend::types::{
    AttemptMove, AttemptPhase, CallMove, CallState, CancelResult, Completion, LedTo, Made, Moved,
    Transition,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::Outcome;

use super::*;

const ADMITTED_MICROS: i64 = 1_800_000_000_000_000;
const OP: &str = "acme.orders.v1.Orders/Create";

fn ts(micros: i64) -> Ts {
    Ts::try_from(micros).expect("the test instant is valid")
}

fn outcome(code: OutcomeCode) -> Outcome {
    Outcome {
        code: code.into(),
        ..Outcome::default()
    }
}

fn op() -> OpId {
    OP.parse().expect("an op id")
}

fn group(name: &str) -> GroupName {
    GroupName::try_from(name).expect("a group name")
}

fn call_move(left: CallState, entered: CallState, ended: Option<Outcome>) -> CallMove {
    CallMove {
        sampled: false,
        trace_id: None,
        led_to: LedTo::Nothing,
        op: op(),
        exchange_pattern: ExchangePattern::RequestStream,
        admitted_at: ts(ADMITTED_MICROS),
        left,
        entered,
        outcome: ended,
    }
}

fn attempt_move(
    name: &str,
    left: AttemptPhase,
    entered: AttemptPhase,
    ended: Option<Outcome>,
) -> AttemptMove {
    AttemptMove {
        attempt: AttemptRef {
            call_id: CallId::generate(),
            branch: Branch::Group(group(name)),
            attempt: AttemptNumber::FIRST,
        },
        op: op(),
        group: group(name),
        left,
        entered,
        outcome: ended,
    }
}

fn new(call: CallMove, attempts: Vec<AttemptMove>) -> Moved {
    Moved {
        made: Made::New,
        call,
        attempts,
    }
}

fn time_out_of_range() -> BackendTimeOutOfRange {
    BackendTimeOutOfRange {
        local: ts(ADMITTED_MICROS),
        offset_micros: i64::MAX,
    }
}

fn reasons(measured: &Measured) -> Vec<String> {
    measured
        .unmeasured
        .iter()
        .map(ToString::to_string)
        .collect()
}

#[test]
fn a_call_a_move_completed_is_finished_with_its_op_pattern_outcome_and_duration() {
    let moved = new(
        call_move(
            CallState::Running,
            CallState::Completed,
            Some(outcome(OutcomeCode::Ok)),
        ),
        Vec::new(),
    );

    let measured = measure_moved(&moved, Ok(ts(ADMITTED_MICROS + 2_500_000)));

    assert_eq!(
        measured.call,
        Some(CallFinished {
            op: op(),
            exchange_pattern: ExchangePattern::RequestStream,
            outcome: OutcomeCode::Ok,
            duration: Duration::from_millis(2_500),
            trace_id: None,
        })
    );
    assert_eq!(measured.attempts, Vec::new());
    assert_eq!(reasons(&measured), Vec::<String>::new());
}

#[test]
fn a_call_a_move_completed_names_the_trace_id_its_move_carried() {
    let mut moved = new(
        call_move(
            CallState::Running,
            CallState::Completed,
            Some(outcome(OutcomeCode::Ok)),
        ),
        Vec::new(),
    );
    moved.call.trace_id = Some("0af7651916cd43dd8448eb211c80319c".to_owned());

    let measured = measure_moved(&moved, Ok(ts(ADMITTED_MICROS + 1)));

    assert_eq!(
        measured.call.and_then(|call| call.trace_id),
        Some("0af7651916cd43dd8448eb211c80319c".to_owned())
    );
}

#[test]
fn a_call_finished_before_its_admission_by_the_nodes_estimate_has_no_duration() {
    let moved = new(
        call_move(
            CallState::Queued,
            CallState::Completed,
            Some(outcome(OutcomeCode::Cancelled)),
        ),
        Vec::new(),
    );

    let measured = measure_moved(&moved, Ok(ts(ADMITTED_MICROS - 5_000)));

    assert_eq!(
        measured.call.map(|finished| finished.duration),
        Some(Duration::ZERO)
    );
}

#[test]
fn a_replay_measures_nothing_whatever_it_names() {
    let moved = Moved {
        made: Made::Replay,
        call: call_move(
            CallState::Completed,
            CallState::Completed,
            Some(outcome(OutcomeCode::Ok)),
        ),
        attempts: vec![attempt_move(
            "payments",
            AttemptPhase::Ended,
            AttemptPhase::Ended,
            Some(outcome(OutcomeCode::Ok)),
        )],
    };

    let measured = measure_moved(&moved, Ok(ts(ADMITTED_MICROS)));

    assert_eq!(measured.call, None);
    assert_eq!(measured.attempts, Vec::new());
    assert_eq!(reasons(&measured), Vec::<String>::new());
}

#[test]
fn a_move_that_found_the_call_and_its_attempt_ended_already_measures_nothing() {
    let moved = new(
        call_move(
            CallState::Completed,
            CallState::Completed,
            Some(outcome(OutcomeCode::Ok)),
        ),
        vec![attempt_move(
            "payments",
            AttemptPhase::Ended,
            AttemptPhase::Ended,
            Some(outcome(OutcomeCode::Ok)),
        )],
    );

    let measured = measure_moved(&moved, Ok(ts(ADMITTED_MICROS)));

    assert_eq!(measured.call, None);
    assert_eq!(measured.attempts, Vec::new());
}

#[test]
fn an_attempt_that_ended_is_reported_with_the_op_and_group_it_names_and_its_outcome() {
    let moved = new(
        call_move(CallState::Running, CallState::Running, None),
        vec![attempt_move(
            "payments",
            AttemptPhase::Running,
            AttemptPhase::Ended,
            Some(outcome(OutcomeCode::ResponderLost)),
        )],
    );

    let measured = measure_moved(&moved, Ok(ts(ADMITTED_MICROS)));

    assert_eq!(
        measured.attempts,
        vec![AttemptEnded {
            op: op(),
            group: group("payments"),
            outcome: OutcomeCode::ResponderLost,
        }]
    );
    assert_eq!(measured.call, None, "the call keeps running");
}

#[test]
fn an_attempt_that_began_stopping_has_not_ended_and_a_stopping_one_that_ended_has() {
    let stopping = new(
        call_move(CallState::Running, CallState::Running, None),
        vec![attempt_move(
            "payments",
            AttemptPhase::Running,
            AttemptPhase::Stopping,
            None,
        )],
    );
    let measured = measure_moved(&stopping, Ok(ts(ADMITTED_MICROS)));
    assert_eq!(measured.attempts, Vec::new());
    assert_eq!(measured.call, None);

    let acknowledged = new(
        call_move(
            CallState::Running,
            CallState::Completed,
            Some(outcome(OutcomeCode::Cancelled)),
        ),
        vec![attempt_move(
            "payments",
            AttemptPhase::Stopping,
            AttemptPhase::Ended,
            Some(outcome(OutcomeCode::Cancelled)),
        )],
    );
    let measured = measure_moved(&acknowledged, Ok(ts(ADMITTED_MICROS)));
    assert_eq!(measured.attempts.len(), 1);
    assert_eq!(
        measured.call.map(|finished| finished.outcome),
        Some(OutcomeCode::Cancelled)
    );
}

#[test]
fn a_move_that_ended_attempts_of_two_groups_reports_each_in_its_own_group() {
    let moved = new(
        call_move(
            CallState::Running,
            CallState::Completed,
            Some(outcome(OutcomeCode::Incomplete)),
        ),
        vec![
            attempt_move(
                "eu",
                AttemptPhase::Running,
                AttemptPhase::Ended,
                Some(outcome(OutcomeCode::Ok)),
            ),
            attempt_move(
                "us",
                AttemptPhase::Stopping,
                AttemptPhase::Ended,
                Some(outcome(OutcomeCode::Cancelled)),
            ),
        ],
    );

    let measured = measure_moved(&moved, Ok(ts(ADMITTED_MICROS)));

    assert_eq!(
        measured.attempts,
        vec![
            AttemptEnded {
                op: op(),
                group: group("eu"),
                outcome: OutcomeCode::Ok,
            },
            AttemptEnded {
                op: op(),
                group: group("us"),
                outcome: OutcomeCode::Cancelled,
            },
        ]
    );
}

#[test]
fn a_finish_the_node_cannot_date_is_not_measured_but_the_attempts_it_ended_are() {
    let moved = new(
        call_move(
            CallState::Running,
            CallState::Completed,
            Some(outcome(OutcomeCode::Ok)),
        ),
        vec![attempt_move(
            "payments",
            AttemptPhase::Running,
            AttemptPhase::Ended,
            Some(outcome(OutcomeCode::Ok)),
        )],
    );

    let measured = measure_moved(&moved, Err(time_out_of_range()));

    assert_eq!(measured.call, None);
    assert_eq!(measured.attempts.len(), 1);
    assert_eq!(
        reasons(&measured),
        vec![time_out_of_range().to_string()],
        "and says why"
    );
}

#[test]
fn an_outcome_no_code_names_is_refused_without_losing_the_rest() {
    for code in [0, 99] {
        let mut unreadable = outcome(OutcomeCode::Ok);
        unreadable.code = code;
        unreadable.call_id = "c_unreadable".to_owned();
        let moved = new(
            call_move(CallState::Running, CallState::Completed, Some(unreadable)),
            vec![attempt_move(
                "payments",
                AttemptPhase::Running,
                AttemptPhase::Ended,
                Some(outcome(OutcomeCode::Ok)),
            )],
        );

        let measured = measure_moved(&moved, Ok(ts(ADMITTED_MICROS)));

        assert_eq!(measured.call, None, "code {code}");
        assert_eq!(measured.attempts.len(), 1, "code {code}");
        assert_eq!(
            measured.unmeasured.len(),
            1,
            "code {code}: {:?}",
            reasons(&measured)
        );
        assert!(
            matches!(
                measured.unmeasured.first(),
                Some(Unmeasured::Record(Unobservable::UnreadableOutcome { call_id, code: found }))
                    if call_id == "c_unreadable" && *found == code
            ),
            "code {code}: {:?}",
            measured.unmeasured
        );
    }
}

#[test]
fn a_completed_call_or_an_ended_attempt_without_an_outcome_is_refused_without_losing_the_rest() {
    let moved = new(
        call_move(CallState::Running, CallState::Completed, None),
        vec![attempt_move(
            "payments",
            AttemptPhase::Running,
            AttemptPhase::Ended,
            Some(outcome(OutcomeCode::Ok)),
        )],
    );
    let measured = measure_moved(&moved, Ok(ts(ADMITTED_MICROS)));
    assert_eq!(measured.call, None);
    assert_eq!(measured.attempts.len(), 1);
    assert!(
        matches!(
            measured.unmeasured.as_slice(),
            [Unmeasured::Record(Unobservable::CompletedWithoutOutcome)]
        ),
        "{:?}",
        measured.unmeasured
    );

    let moved = new(
        call_move(
            CallState::Running,
            CallState::Completed,
            Some(outcome(OutcomeCode::Ok)),
        ),
        vec![attempt_move(
            "payments",
            AttemptPhase::Running,
            AttemptPhase::Ended,
            None,
        )],
    );
    let measured = measure_moved(&moved, Ok(ts(ADMITTED_MICROS)));
    assert_eq!(measured.attempts, Vec::new());
    assert_eq!(
        measured.call.map(|finished| finished.outcome),
        Some(OutcomeCode::Ok)
    );
    assert!(
        matches!(
            measured.unmeasured.as_slice(),
            [Unmeasured::Record(
                Unobservable::AttemptEndedWithoutOutcome { attempt: 1 }
            )]
        ),
        "{:?}",
        measured.unmeasured
    );
}

#[test]
fn only_a_move_a_transition_made_is_read_and_each_answer_that_made_none_has_none() {
    let moved = new(
        call_move(CallState::Admitted, CallState::Queued, None),
        Vec::new(),
    );
    let accepted = Completion::Accepted {
        is_final: false,
        moved: moved.clone(),
    };
    assert_eq!(moved_by_completion(&accepted), Some(&moved));
    assert_eq!(moved_by_completion(&Completion::AlreadyCompleted), None);
    assert_eq!(moved_by_completion(&Completion::Gone), None);

    assert_eq!(
        moved_by_transition(&Transition::Applied(moved.clone())),
        Some(&moved)
    );
    assert_eq!(moved_by_transition(&Transition::Stale), None);

    let call_id = CallId::generate();
    let stopping = CancelResult::Stopping {
        call_id,
        moved: moved.clone(),
    };
    assert_eq!(moved_by_cancel(&stopping), Some((&call_id, &moved)));
    let finished = CancelResult::Finished {
        call_id,
        outcome: outcome(OutcomeCode::Cancelled),
        moved: moved.clone(),
    };
    assert_eq!(moved_by_cancel(&finished), Some((&call_id, &moved)));
    assert_eq!(moved_by_cancel(&CancelResult::NotFound), None);
}

fn leading_to(led_to: LedTo, made: Made) -> Moved {
    Moved {
        made,
        call: CallMove {
            sampled: false,
            trace_id: None,
            led_to,
            ..call_move(CallState::Running, CallState::Running, None)
        },
        attempts: vec![attempt_move(
            "payments",
            AttemptPhase::Running,
            AttemptPhase::Ended,
            Some(outcome(OutcomeCode::ResponderLost)),
        )],
    }
}

#[test]
fn a_retry_a_move_names_is_measured_with_the_op_and_the_outcome_of_the_attempt_retried() {
    let moved = leading_to(
        LedTo::Retry {
            outcome: outcome(OutcomeCode::ResponderLost),
            attempt: AttemptNumber::FIRST,
            at: ts(ADMITTED_MICROS),
        },
        Made::New,
    );

    let measured = measure_moved(&moved, Ok(ts(ADMITTED_MICROS)));

    assert_eq!(
        measured.retried,
        Some(Retried {
            op: op(),
            outcome: OutcomeCode::ResponderLost
        })
    );
    assert_eq!(measured.redelivered, None);
    assert_eq!(reasons(&measured), Vec::<String>::new());
}

#[test]
fn a_redelivery_a_move_names_is_measured_with_the_op_and_the_group() {
    let moved = leading_to(
        LedTo::Redelivery {
            group: group("payments"),
        },
        Made::New,
    );

    let measured = measure_moved(&moved, Ok(ts(ADMITTED_MICROS)));

    assert_eq!(
        measured.redelivered,
        Some(Redelivered {
            op: op(),
            group: group("payments")
        })
    );
    assert_eq!(measured.retried, None);
    assert_eq!(reasons(&measured), Vec::<String>::new());
}

#[test]
fn a_move_that_led_to_nothing_measures_neither_a_retry_nor_a_redelivery() {
    let measured = measure_moved(
        &leading_to(LedTo::Nothing, Made::New),
        Ok(ts(ADMITTED_MICROS)),
    );

    assert_eq!((measured.retried, measured.redelivered), (None, None));
}

#[test]
fn a_replay_that_names_a_retry_or_a_redelivery_measures_neither() {
    for led_to in [
        LedTo::Retry {
            outcome: outcome(OutcomeCode::ResponderLost),
            attempt: AttemptNumber::FIRST,
            at: ts(ADMITTED_MICROS),
        },
        LedTo::Redelivery {
            group: group("payments"),
        },
    ] {
        let measured = measure_moved(&leading_to(led_to, Made::Replay), Ok(ts(ADMITTED_MICROS)));

        assert_eq!((measured.retried, measured.redelivered), (None, None));
    }
}

#[test]
fn a_retry_whose_outcome_no_code_names_is_refused_without_losing_the_attempt_that_ended() {
    let moved = leading_to(
        LedTo::Retry {
            outcome: Outcome {
                code: 999,
                ..Outcome::default()
            },
            attempt: AttemptNumber::FIRST,
            at: ts(ADMITTED_MICROS),
        },
        Made::New,
    );

    let measured = measure_moved(&moved, Ok(ts(ADMITTED_MICROS)));

    assert_eq!(measured.retried, None);
    assert_eq!(
        reasons(&measured),
        vec![
            "the retry of the attempt is not counted: its outcome has the code 999, which no outcome code names"
                .to_owned()
        ]
    );
    assert_eq!(measured.attempts.len(), 1);
}
