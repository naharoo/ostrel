use bytes::Bytes;
use ostrel_backend::types::AppErrorBlobError;
use ostrel_gateway_proto::identifiers::CallId;

use super::*;
use crate::state::test_support::{
    app_error_result, declared_error, malformed_app_error_result, reported,
};

fn attempt_level(code: OutcomeCode, executed: Executed) -> Outcome {
    Outcome {
        code: code.into(),
        executed: executed.into(),
        ..Outcome::default()
    }
}

#[test]
fn a_result_with_a_malformed_app_error_does_not_parse() {
    assert_eq!(
        ReportedResult::parse(malformed_app_error_result()),
        Err(AppErrorBlobError::Undecodable)
    );
}

#[test]
fn a_parsed_result_keeps_the_result_it_was_parsed_from() {
    assert_eq!(
        reported(app_error_result(true)).result(),
        &app_error_result(true)
    );
}

#[test]
fn an_ok_wins_and_executed() {
    let result = AttemptResult::Ok {
        result: Bytes::from_static(b"done"),
    };

    for stopping in [false, true] {
        assert_eq!(
            of_result(&reported(result.clone()), stopping),
            ResultOutcome {
                outcome: attempt_level(OutcomeCode::Ok, Executed::Yes),
                wins: true,
            }
        );
    }
}

#[test]
fn a_non_retryable_declared_error_wins_and_executed() {
    assert_eq!(
        of_result(&reported(app_error_result(false)), false),
        ResultOutcome {
            outcome: Outcome {
                app_error: Some(declared_error(false)),
                ..attempt_level(OutcomeCode::AppError, Executed::Yes)
            },
            wins: true,
        }
    );
}

#[test]
fn a_retryable_declared_error_does_not_win_and_vouches_nothing_executed() {
    assert_eq!(
        of_result(&reported(app_error_result(true)), false),
        ResultOutcome {
            outcome: Outcome {
                app_error: Some(declared_error(true)),
                ..attempt_level(OutcomeCode::AppError, Executed::No)
            },
            wins: false,
        }
    );
}

#[test]
fn a_failure_does_not_win_and_keeps_its_detail() {
    let failed = AttemptResult::Failed {
        detail: "handler crashed".to_owned(),
        detail_code: "PANIC".to_owned(),
    };

    assert_eq!(
        of_result(&reported(failed), false),
        ResultOutcome {
            outcome: Outcome {
                detail: "handler crashed".to_owned(),
                detail_code: "PANIC".to_owned(),
                ..attempt_level(OutcomeCode::ResponderFailed, Executed::Unknown)
            },
            wins: false,
        }
    );
}

#[test]
fn a_cancel_acknowledged_by_a_stopping_attempt_is_cancelled() {
    assert_eq!(
        of_result(&reported(AttemptResult::Cancelled), true),
        ResultOutcome {
            outcome: attempt_level(OutcomeCode::Cancelled, Executed::Unknown),
            wins: false,
        }
    );
}

#[test]
fn a_cancel_nobody_requested_is_a_responder_failure() {
    assert_eq!(
        of_result(&reported(AttemptResult::Cancelled), false),
        ResultOutcome {
            outcome: Outcome {
                detail_code: "UNREQUESTED_CANCEL".to_owned(),
                ..attempt_level(OutcomeCode::ResponderFailed, Executed::Unknown)
            },
            wins: false,
        }
    );
}

#[test]
fn an_outcome_of_a_code_has_only_that_code() {
    assert_eq!(
        of_code(OutcomeCode::DeadlineExceeded),
        Outcome {
            code: OutcomeCode::DeadlineExceeded.into(),
            ..Outcome::default()
        }
    );
}

#[test]
fn a_decided_outcome_keeps_its_code_and_details_but_not_what_the_backend_records() {
    let given = Outcome {
        code: OutcomeCode::Overloaded.into(),
        executed: Executed::Yes.into(),
        reject_reason: 3,
        app_error: None,
        detail: "no capacity".to_owned(),
        detail_code: "QUEUE_FULL".to_owned(),
        attempts: 7,
        retry_after: None,
        call_id: "c_other".to_owned(),
        quota_limit: None,
    };

    assert_eq!(
        decided(&given),
        Ok(Outcome {
            code: OutcomeCode::Overloaded.into(),
            reject_reason: 3,
            detail: "no capacity".to_owned(),
            detail_code: "QUEUE_FULL".to_owned(),
            ..Outcome::default()
        })
    );
}

#[test]
fn a_decided_outcome_is_never_a_responders_result_nor_missing_nor_unknown() {
    let with_code = |code: i32| Outcome {
        code,
        ..Outcome::default()
    };

    assert_eq!(
        decided(&with_code(OutcomeCode::Ok.into())),
        Err(DecidedOutcomeError::ResponderOnly { code: "OK" })
    );
    assert_eq!(
        decided(&with_code(OutcomeCode::AppError.into())),
        Err(DecidedOutcomeError::ResponderOnly { code: "APP_ERROR" })
    );
    assert_eq!(
        decided(&with_code(OutcomeCode::Unspecified.into())),
        Err(DecidedOutcomeError::Unspecified)
    );
    assert_eq!(
        decided(&with_code(99)),
        Err(DecidedOutcomeError::Unknown { value: 99 })
    );
}

#[test]
fn decided_outcome_errors_say_what_is_wrong() {
    assert_eq!(
        DecidedOutcomeError::ResponderOnly { code: "OK" }.to_string(),
        "an outcome the core decides cannot be OK: only a responder's result is"
    );
    assert_eq!(
        DecidedOutcomeError::Unspecified.to_string(),
        "an outcome the core decides needs an outcome code"
    );
    assert_eq!(
        DecidedOutcomeError::Unknown { value: 99 }.to_string(),
        "an outcome the core decides has the unknown outcome code 99"
    );
}

#[test]
fn an_attempt_outcome_carries_the_source_and_whether_the_attempt_executed() {
    let source = Outcome {
        detail_code: "DRAIN_TIMEOUT".to_owned(),
        attempts: 3,
        call_id: "c_other".to_owned(),
        ..attempt_level(OutcomeCode::ResponderFailed, Executed::No)
    };

    assert_eq!(
        for_attempt(&source, Executed::Unknown),
        Outcome {
            detail_code: "DRAIN_TIMEOUT".to_owned(),
            ..attempt_level(OutcomeCode::ResponderFailed, Executed::Unknown)
        }
    );
}

#[test]
fn a_call_outcome_carries_the_source_the_call_id_the_attempts_and_whether_it_executed() {
    let call_id = CallId::generate();
    let source = Outcome {
        detail: "drained".to_owned(),
        attempts: 9,
        call_id: "c_other".to_owned(),
        ..attempt_level(OutcomeCode::ResponderFailed, Executed::No)
    };

    assert_eq!(
        for_call(&source, call_id, 1, Executed::Unknown),
        Outcome {
            detail: "drained".to_owned(),
            attempts: 1,
            call_id: call_id.to_string(),
            ..attempt_level(OutcomeCode::ResponderFailed, Executed::Unknown)
        }
    );
}

#[test]
fn a_call_executed_if_its_winning_result_did() {
    assert_eq!(call_executed(true, [Executed::Yes]), Executed::Yes);
}

#[test]
fn a_call_executed_unknown_if_any_attempt_may_have_run() {
    assert_eq!(call_executed(false, [Executed::Unknown]), Executed::Unknown);
    assert_eq!(
        call_executed(false, [Executed::No, Executed::Yes]),
        Executed::Unknown
    );
}

#[test]
fn a_call_did_not_execute_if_no_attempt_did() {
    assert_eq!(call_executed(false, []), Executed::No);
    assert_eq!(call_executed(false, [Executed::No]), Executed::No);
}
