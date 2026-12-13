use bytes::Bytes;
use ostrel_backend::types::AppErrorBlob;
use ostrel_proto::ostrel::gateway::v1::{AppError, RejectReason};
use prost::Message as _;

use super::*;
use crate::error::RedisBackendError;
use crate::scripts::ScriptName;

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn declared(retryable: bool) -> AppError {
    AppError {
        r#type: "acme.orders.v1.OutOfStock".to_owned(),
        payload: vec![0, 1, 0xff],
        retryable,
        message: "out of stock".to_owned(),
    }
}

fn app_error_result(retryable: bool) -> AttemptResult {
    AttemptResult::AppError {
        err: AppErrorBlob(Bytes::from(declared(retryable).encode_to_vec())),
        retryable,
    }
}

fn details_of(outcome: &Outcome) -> Vec<u8> {
    encoded_details(outcome)
}

/// An outcome whose only field is a `retry_after` of 2 s, decoded from its encoding.
fn retrying_after_two_seconds() -> Outcome {
    Outcome::decode(&[0x42, 0x02, 0x08, 0x02][..]).unwrap()
}

fn attempt_ended(code: OutcomeCode, executed: Executed, details: Vec<u8>) -> AttemptOutcome {
    AttemptOutcome {
        code,
        executed,
        details,
    }
}

fn internal(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

fn invalid_detail(error: BackendError) -> String {
    let BackendError::Invalid { detail } = error else {
        panic!("expected an invalid request, got {error:?}");
    };
    detail
}

fn row(values: Vec<Value>) -> Fields {
    Fields::new(ScriptName::Call, Value::Array(values)).unwrap()
}

#[test]
fn the_details_of_an_outcome_are_everything_but_its_code_execution_attempts_and_call() {
    let expected = Outcome {
        reject_reason: RejectReason::InvalidArgument.into(),
        app_error: Some(declared(false)),
        detail: "bad request".to_owned(),
        detail_code: "FIELD".to_owned(),
        ..retrying_after_two_seconds()
    };
    let outcome = Outcome {
        code: OutcomeCode::Rejected.into(),
        executed: Executed::No.into(),
        attempts: 3,
        call_id: CALL.to_owned(),
        ..expected.clone()
    };

    let details = Outcome::decode(encoded_details(&outcome).as_slice()).unwrap();

    assert_eq!(details, expected);
}

#[test]
fn an_outcome_without_details_has_empty_details() {
    let outcome = Outcome {
        code: OutcomeCode::Cancelled.into(),
        executed: Executed::Unknown.into(),
        attempts: 1,
        call_id: CALL.to_owned(),
        ..Outcome::default()
    };

    assert_eq!(encoded_details(&outcome), Vec::<u8>::new());
}

#[test]
fn a_decided_outcome_keeps_its_code_and_details_only() {
    let outcome = Outcome {
        code: OutcomeCode::ResponderFailed.into(),
        executed: Executed::Yes.into(),
        attempts: 7,
        call_id: "c_not_this_call".to_owned(),
        detail: "drained".to_owned(),
        detail_code: "DRAIN_TIMEOUT".to_owned(),
        ..Outcome::default()
    };

    let decided = DecidedOutcome::parse(&outcome).unwrap();

    assert_eq!(decided.code(), OutcomeCode::ResponderFailed);
    assert_eq!(
        decided.details(),
        details_of(&Outcome {
            detail: "drained".to_owned(),
            detail_code: "DRAIN_TIMEOUT".to_owned(),
            ..Outcome::default()
        })
        .as_slice()
    );
}

#[test]
fn every_code_but_a_responders_is_one_the_core_decides() {
    for code in [
        OutcomeCode::Rejected,
        OutcomeCode::Throttled,
        OutcomeCode::Overloaded,
        OutcomeCode::NoResponders,
        OutcomeCode::Unavailable,
        OutcomeCode::ResponderLost,
        OutcomeCode::ResponderFailed,
        OutcomeCode::DeadlineExceeded,
        OutcomeCode::Cancelled,
        OutcomeCode::StreamInterrupted,
        OutcomeCode::Incomplete,
        OutcomeCode::IdempotencyConflict,
        OutcomeCode::ResultExpired,
        OutcomeCode::Internal,
    ] {
        let outcome = Outcome {
            code: code.into(),
            ..Outcome::default()
        };

        assert_eq!(
            DecidedOutcome::parse(&outcome).map(|decided| decided.code()),
            Ok(code)
        );
    }
}

#[test]
fn the_core_never_decides_a_responders_code_no_code_or_an_unknown_one() {
    let with_code = |code: i32| Outcome {
        code,
        ..Outcome::default()
    };
    let refused = [
        (
            with_code(OutcomeCode::Ok.into()),
            DecidedOutcomeError::ResponderOnly { code: "OK" },
        ),
        (
            with_code(OutcomeCode::AppError.into()),
            DecidedOutcomeError::ResponderOnly { code: "APP_ERROR" },
        ),
        (
            with_code(OutcomeCode::Unspecified.into()),
            DecidedOutcomeError::Unspecified,
        ),
        (with_code(99), DecidedOutcomeError::Unknown { value: 99 }),
    ];

    for (outcome, error) in refused {
        assert_eq!(DecidedOutcome::parse(&outcome), Err(error));
    }
}

#[test]
fn a_decided_outcome_error_is_an_invalid_request_saying_why() {
    let cases = [
        (
            DecidedOutcomeError::ResponderOnly { code: "OK" },
            "an outcome the core decides cannot be OK: only a responder's result is",
        ),
        (
            DecidedOutcomeError::Unspecified,
            "an outcome the core decides needs an outcome code",
        ),
        (
            DecidedOutcomeError::Unknown { value: 99 },
            "an outcome the core decides has the unknown outcome code 99",
        ),
    ];

    for (error, detail) in cases {
        assert_eq!(invalid_detail(BackendError::from(error)), detail);
    }
}

#[test]
fn an_ok_wins_and_ends_its_attempt_executed() {
    let reported = ReportedResult::parse(&AttemptResult::Ok {
        result: Bytes::from_static(b"order 42"),
    })
    .unwrap();

    let ok = attempt_ended(OutcomeCode::Ok, Executed::Yes, Vec::new());
    assert!(reported.wins);
    assert_eq!((reported.running, reported.stopping), (ok.clone(), ok));
}

#[test]
fn a_non_retryable_declared_error_wins_and_carries_the_error() {
    let reported = ReportedResult::parse(&app_error_result(false)).unwrap();

    let declared_error = attempt_ended(
        OutcomeCode::AppError,
        Executed::Yes,
        details_of(&Outcome {
            app_error: Some(declared(false)),
            ..Outcome::default()
        }),
    );
    assert!(reported.wins);
    assert_eq!(
        (reported.running, reported.stopping),
        (declared_error.clone(), declared_error)
    );
}

#[test]
fn a_retryable_declared_error_does_not_win_and_did_not_execute() {
    let reported = ReportedResult::parse(&app_error_result(true)).unwrap();

    let declared_error = attempt_ended(
        OutcomeCode::AppError,
        Executed::No,
        details_of(&Outcome {
            app_error: Some(declared(true)),
            ..Outcome::default()
        }),
    );
    assert!(!reported.wins);
    assert_eq!(
        (reported.running, reported.stopping),
        (declared_error.clone(), declared_error)
    );
}

#[test]
fn a_failure_does_not_win_and_carries_its_detail() {
    let reported = ReportedResult::parse(&AttemptResult::Failed {
        detail: "handler crashed".to_owned(),
        detail_code: "PANIC".to_owned(),
    })
    .unwrap();

    let crashed = attempt_ended(
        OutcomeCode::ResponderFailed,
        Executed::Unknown,
        details_of(&Outcome {
            detail: "handler crashed".to_owned(),
            detail_code: "PANIC".to_owned(),
            ..Outcome::default()
        }),
    );
    assert!(!reported.wins);
    assert_eq!(
        (reported.running, reported.stopping),
        (crashed.clone(), crashed)
    );
}

#[test]
fn a_cancel_acknowledges_a_stop_and_is_an_unrequested_cancel_otherwise() {
    let reported = ReportedResult::parse(&AttemptResult::Cancelled).unwrap();

    assert!(!reported.wins);
    assert_eq!(
        reported.stopping,
        attempt_ended(OutcomeCode::Cancelled, Executed::Unknown, Vec::new())
    );
    assert_eq!(
        reported.running,
        attempt_ended(
            OutcomeCode::ResponderFailed,
            Executed::Unknown,
            details_of(&Outcome {
                detail_code: "UNREQUESTED_CANCEL".to_owned(),
                ..Outcome::default()
            })
        )
    );
}

#[test]
fn a_malformed_declared_error_is_refused() {
    let blob = |error: AppError| AppErrorBlob(Bytes::from(error.encode_to_vec()));
    let refused = [
        (
            AppErrorBlob(Bytes::from_static(&[0x0a, 0x05, b'a'])),
            false,
            AppErrorBlobError::Undecodable,
        ),
        (
            blob(AppError {
                r#type: String::new(),
                ..declared(false)
            }),
            false,
            AppErrorBlobError::NoType,
        ),
        (
            blob(declared(true)),
            false,
            AppErrorBlobError::RetryableMismatch {
                blob: true,
                result: false,
            },
        ),
    ];

    for (err, retryable, error) in refused {
        assert_eq!(
            ReportedResult::parse(&AttemptResult::AppError { err, retryable }),
            Err(error)
        );
    }
}

#[test]
fn a_replay_is_identified_by_every_field_of_its_result() {
    let identity = |result: AttemptResult| ReportedResult::parse(&result).unwrap().identity;
    let ok = |bytes: &'static [u8]| AttemptResult::Ok {
        result: Bytes::from_static(bytes),
    };
    let failed = |detail: &str, detail_code: &str| AttemptResult::Failed {
        detail: detail.to_owned(),
        detail_code: detail_code.to_owned(),
    };
    let results = [
        ok(b""),
        ok(b"order 42"),
        ok(b"order 43"),
        app_error_result(false),
        app_error_result(true),
        failed("ab", "c"),
        failed("a", "bc"),
        failed("", ""),
        AttemptResult::Cancelled,
    ];

    for (index, result) in results.iter().enumerate() {
        assert_eq!(identity(result.clone()), identity(result.clone()));
        for other in results.iter().skip(index + 1) {
            assert_ne!(
                identity(result.clone()),
                identity(other.clone()),
                "{result:?} and {other:?}"
            );
        }
    }
}

#[test]
fn a_reported_result_is_sent_as_its_identity_whether_it_wins_both_attempt_outcomes_and_its_payload()
{
    let reported = ReportedResult::parse(&AttemptResult::Cancelled).unwrap();

    let args = reported.push_args(ScriptArgs::new().text("before"));

    assert_eq!(
        args,
        ScriptArgs::new()
            .text("before")
            .bytes(&reported.identity)
            .text("0")
            .text("RESPONDER_FAILED")
            .text("UNKNOWN")
            .bytes(&reported.running.details)
            .text("CANCELLED")
            .text("UNKNOWN")
            .bytes(&[])
            .bytes(&[])
    );
    let winning = ReportedResult::parse(&AttemptResult::Ok {
        result: Bytes::from_static(b"order 42"),
    })
    .unwrap();
    assert_eq!(
        winning.push_args(ScriptArgs::new()),
        ScriptArgs::new()
            .bytes(&winning.identity)
            .text("1")
            .text("OK")
            .text("YES")
            .bytes(&[])
            .text("OK")
            .text("YES")
            .bytes(&[])
            .bytes(b"order 42")
    );
}

#[test]
fn only_an_ok_carries_a_response_payload_for_the_stored_result() {
    let cases = [
        (
            AttemptResult::Ok {
                result: Bytes::from_static(b"order 42"),
            },
            b"order 42".to_vec(),
        ),
        (
            AttemptResult::Ok {
                result: Bytes::new(),
            },
            Vec::new(),
        ),
        (app_error_result(false), Vec::new()),
        (app_error_result(true), Vec::new()),
        (
            AttemptResult::Failed {
                detail: "boom".to_owned(),
                detail_code: "CRASHED".to_owned(),
            },
            Vec::new(),
        ),
        (AttemptResult::Cancelled, Vec::new()),
    ];

    for (result, payload) in cases {
        assert_eq!(
            ReportedResult::parse(&result).unwrap().payload,
            payload,
            "{result:?}"
        );
    }
}

#[test]
fn an_absent_outcome_reads_as_none() {
    assert_eq!(read_outcome(row(Vec::new())).unwrap(), None);
    assert_eq!(call_outcome(row(Vec::new()), CALL).unwrap(), None);
}

#[test]
fn an_outcome_reads_its_code_execution_attempts_and_details() {
    let details = details_of(&Outcome {
        app_error: Some(declared(false)),
        detail: "out".to_owned(),
        ..Outcome::default()
    });
    let stored = || {
        row(vec![
            text("APP_ERROR"),
            text("YES"),
            Value::Int(1),
            Value::BulkString(details.clone()),
        ])
    };
    let attempt = Outcome {
        code: OutcomeCode::AppError.into(),
        executed: Executed::Yes.into(),
        attempts: 1,
        app_error: Some(declared(false)),
        detail: "out".to_owned(),
        ..Outcome::default()
    };

    assert_eq!(read_outcome(stored()).unwrap(), Some(attempt.clone()));
    assert_eq!(
        call_outcome(stored(), CALL).unwrap(),
        Some(Outcome {
            call_id: CALL.to_owned(),
            ..attempt
        })
    );
}

#[test]
fn an_outcome_with_empty_details_has_none() {
    let stored = row(vec![text("CANCELLED"), text("NO"), Value::Int(0), text("")]);

    assert_eq!(
        read_outcome(stored).unwrap(),
        Some(Outcome {
            code: OutcomeCode::Cancelled.into(),
            executed: Executed::No.into(),
            ..Outcome::default()
        })
    );
}

#[test]
fn an_unreadable_outcome_is_unexpected() {
    let cases = [
        (
            vec![text("LATE"), text("NO"), Value::Int(0), text("")],
            "an outcome code",
            "bulk-string(<4 bytes>)",
        ),
        (
            vec![text("CANCELLED"), text("MAYBE"), Value::Int(0), text("")],
            "an execution",
            "bulk-string(<5 bytes>)",
        ),
        (
            vec![
                text("CANCELLED"),
                text("NO"),
                Value::Int(0),
                Value::BulkString(vec![0xff]),
            ],
            "encoded outcome details",
            "bulk-string(<1 bytes>)",
        ),
        (
            vec![
                text("CANCELLED"),
                text("NO"),
                Value::Int(0),
                text(""),
                text(""),
            ],
            "no more fields",
            "bulk-string(<0 bytes>)",
        ),
    ];

    for (values, expected, found) in cases {
        let error = read_outcome(row(values)).unwrap_err();

        assert_eq!(
            internal(&error),
            &RedisBackendError::UnexpectedReply {
                script: "call",
                expected,
                found: found.to_owned(),
            }
        );
    }
}
