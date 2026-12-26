use ostrel_backend::types::{AppErrorBlob, AppErrorBlobError, AttemptResult};
use ostrel_gateway_proto::ostrel::gateway::v1::{AppError, Executed, Outcome, OutcomeCode};

use super::*;

fn blob(retryable: bool) -> AppErrorBlob {
    AppErrorBlob(
        AppError {
            r#type: "acme.OutOfStock".to_owned(),
            retryable,
            ..AppError::default()
        }
        .encode_to_vec()
        .into(),
    )
}

fn decided(code: OutcomeCode) -> Outcome {
    Outcome {
        code: code.into(),
        detail_code: "WHY".to_owned(),
        attempts: 7,
        call_id: "not kept".to_owned(),
        ..Outcome::default()
    }
}

#[test]
fn an_ok_result_wins_with_its_payload_whether_its_attempt_runs_or_stops() {
    let reported = ReportedResult::parse(&AttemptResult::Ok {
        result: b"done".to_vec().into(),
    })
    .unwrap();

    assert!(reported.wins);
    assert_eq!(reported.payload, b"done");
    assert_eq!(reported.running, reported.stopping);
    assert_eq!(reported.running.code, "OK");
    assert_eq!(reported.running.executed, "YES");
}

#[test]
fn a_declared_error_that_is_not_retryable_wins_and_one_that_is_does_not() {
    let final_error = ReportedResult::parse(&AttemptResult::AppError {
        err: blob(false),
        retryable: false,
    })
    .unwrap();
    let retryable = ReportedResult::parse(&AttemptResult::AppError {
        err: blob(true),
        retryable: true,
    })
    .unwrap();

    assert!(final_error.wins);
    assert_eq!(final_error.running.executed, "YES");
    assert!(!retryable.wins);
    assert_eq!(retryable.running.executed, "NO");
    assert_eq!(retryable.running.code, "APP_ERROR");
}

#[test]
fn a_declared_error_whose_flag_disagrees_with_its_result_is_refused() {
    assert_eq!(
        ReportedResult::parse(&AttemptResult::AppError {
            err: blob(true),
            retryable: false,
        }),
        Err(AppErrorBlobError::RetryableMismatch {
            blob: true,
            result: false
        })
    );
}

#[test]
fn a_failure_never_wins_and_keeps_its_detail_in_the_details() {
    let reported = ReportedResult::parse(&AttemptResult::Failed {
        detail: "boom".to_owned(),
        detail_code: "BOOM".to_owned(),
    })
    .unwrap();

    let details = Outcome::decode(reported.running.details.as_slice()).unwrap();
    assert!(!reported.wins);
    assert_eq!(reported.running.code, "RESPONDER_FAILED");
    assert_eq!(reported.running.executed, "UNKNOWN");
    assert_eq!(
        (details.detail.as_str(), details.detail_code.as_str()),
        ("boom", "BOOM")
    );
}

#[test]
fn a_cancelled_result_is_an_unrequested_cancel_while_running_and_cancelled_while_stopping() {
    let reported = ReportedResult::parse(&AttemptResult::Cancelled).unwrap();

    let running = Outcome::decode(reported.running.details.as_slice()).unwrap();
    assert!(!reported.wins);
    assert_eq!(reported.running.code, "RESPONDER_FAILED");
    assert_eq!(running.detail_code, "UNREQUESTED_CANCEL");
    assert_eq!(reported.stopping.code, "CANCELLED");
    assert_eq!(reported.stopping.details.len(), 0);
}

#[test]
fn two_different_results_have_different_identities_and_a_repeated_one_has_the_same() {
    let ok = |bytes: &[u8]| AttemptResult::Ok {
        result: bytes.to_vec().into(),
    };
    let identity = |result: &AttemptResult| ReportedResult::parse(result).unwrap().identity;

    assert_eq!(identity(&ok(b"a")), identity(&ok(b"a")));
    assert_ne!(identity(&ok(b"a")), identity(&ok(b"b")));
    assert_ne!(identity(&ok(b"")), identity(&AttemptResult::Cancelled));
}

#[test]
fn the_parts_of_an_identity_cannot_be_shifted_into_each_other() {
    let failed = |detail: &str, detail_code: &str| AttemptResult::Failed {
        detail: detail.to_owned(),
        detail_code: detail_code.to_owned(),
    };
    let identity = |result: &AttemptResult| ReportedResult::parse(result).unwrap().identity;

    assert_ne!(identity(&failed("ab", "c")), identity(&failed("a", "bc")));
}

#[test]
fn a_decided_outcome_keeps_its_code_and_the_details_and_drops_what_the_backend_fills() {
    let outcome = DecidedOutcome::parse(&decided(OutcomeCode::DeadlineExceeded)).unwrap();

    let details = Outcome::decode(outcome.details()).unwrap();
    assert_eq!(outcome.code(), OutcomeCode::DeadlineExceeded);
    assert_eq!(details.detail_code, "WHY");
    assert_eq!((details.attempts, details.call_id.as_str()), (0, ""));
}

#[test]
fn only_a_responders_result_can_be_ok_or_a_declared_error() {
    assert_eq!(
        DecidedOutcome::parse(&decided(OutcomeCode::Ok)),
        Err(DecidedOutcomeError::ResponderOnly { code: "OK" })
    );
    assert_eq!(
        DecidedOutcome::parse(&decided(OutcomeCode::AppError)),
        Err(DecidedOutcomeError::ResponderOnly { code: "APP_ERROR" })
    );
}

#[test]
fn an_outcome_with_no_code_or_an_unknown_one_is_not_decided() {
    assert_eq!(
        DecidedOutcome::parse(&decided(OutcomeCode::Unspecified)),
        Err(DecidedOutcomeError::Unspecified)
    );
    let unknown = Outcome {
        code: 9_999,
        ..Outcome::default()
    };
    assert_eq!(
        DecidedOutcome::parse(&unknown),
        Err(DecidedOutcomeError::Unknown { value: 9_999 })
    );
}

#[test]
fn a_decided_outcome_error_is_an_invalid_request() {
    let error: BackendError = DecidedOutcomeError::Unspecified.into();

    assert!(matches!(error, BackendError::Invalid { .. }), "{error:?}");
}

#[test]
fn stored_columns_without_a_code_are_no_outcome() {
    assert_eq!(
        outcome_of(None, None, None, None, "c", "test").unwrap(),
        None
    );
}

#[test]
fn stored_columns_read_back_as_the_outcome_with_the_call_id_given() {
    let details = Outcome {
        detail_code: "WHY".to_owned(),
        ..Outcome::default()
    }
    .encode_to_vec();

    let outcome = outcome_of(
        Some("CANCELLED".to_owned()),
        Some("NO".to_owned()),
        Some(3),
        Some(details),
        "c_1",
        "test",
    )
    .unwrap()
    .unwrap();

    assert_eq!(outcome.code(), OutcomeCode::Cancelled);
    assert_eq!(outcome.executed(), Executed::No);
    assert_eq!((outcome.attempts, outcome.call_id.as_str()), (3, "c_1"));
    assert_eq!(outcome.detail_code, "WHY");
}

#[test]
fn a_missing_execution_is_unspecified_and_missing_attempts_are_none() {
    let outcome = outcome_of(Some("OK".to_owned()), None, None, None, "", "test")
        .unwrap()
        .unwrap();

    assert_eq!(outcome.executed(), Executed::Unspecified);
    assert_eq!(outcome.attempts, 0);
}

#[test]
fn a_stored_code_the_protocol_does_not_name_is_an_unexpected_reply() {
    assert!(outcome_of(Some("NOPE".to_owned()), None, None, None, "", "test").is_err());
    assert!(
        outcome_of(
            Some("OK".to_owned()),
            Some("NOPE".to_owned()),
            None,
            None,
            "",
            "test"
        )
        .is_err()
    );
    assert!(outcome_of(Some("OK".to_owned()), None, Some(-1), None, "", "test").is_err());
    assert!(
        outcome_of(
            Some("OK".to_owned()),
            None,
            None,
            Some(vec![0xff]),
            "",
            "test"
        )
        .is_err()
    );
}
