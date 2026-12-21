use bytes::Bytes;
use ostrel_backend::types::{
    AppErrorBlob, AttemptMove, AttemptPhase, CallMove, CallState, LedTo, Made, Moved, NextError,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use super::*;
use crate::error::RedisBackendError;
use crate::test_support::{CREATE, MOVED_ADMITTED_AT, MOVED_GROUP, create, moved_group, ts};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn attempt() -> AttemptRef {
    AttemptRef {
        call_id: CALL.parse::<CallId>().unwrap(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::try_from(2).unwrap(),
    }
}

fn ok() -> AttemptResult {
    AttemptResult::Ok {
        result: Bytes::from_static(b"order 42"),
    }
}

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn tagged(tag: &str) -> Value {
    Value::Array(vec![text(tag)])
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

#[test]
fn a_final_result_is_sent_with_its_attempt_and_what_it_makes_of_it() {
    let attempt = attempt();

    let completing = Completing::new(&attempt, &ok(), &Next::Final).unwrap();

    assert_eq!(
        completing.args(),
        ReportedResult::parse(&ok())
            .unwrap()
            .push_args(ScriptArgs::new().text(CALL).text("").text(2))
            .text(8)
            .text("final")
            .text("")
            .text("")
    );
}

#[test]
fn a_result_cannot_keep_its_attempt_live() {
    let attempt = attempt();
    let stop = Next::Stop {
        pending_outcome: Outcome {
            code: OutcomeCode::DeadlineExceeded.into(),
            ..Outcome::default()
        },
    };

    assert_eq!(
        Completing::new(&attempt, &ok(), &stop).unwrap_err(),
        CompleteError::KeepsAttemptLive
    );
}

#[test]
fn a_continuation_that_ends_the_attempt_is_sent_with_its_time_and_the_span_id_of_a_redelivery() {
    let attempt = attempt();
    let args_of = |next: &Next| Completing::new(&attempt, &ok(), next).unwrap().args();
    let with = |kind: &str, at: &str, span: &str| {
        ReportedResult::parse(&ok())
            .unwrap()
            .push_args(ScriptArgs::new().text(CALL).text("").text(2))
            .text(8)
            .text(kind)
            .text(at)
            .text(span)
    };

    assert_eq!(args_of(&Next::RetryAt(ts(5))), with("retry", "5", ""));
    assert_eq!(
        args_of(&Next::Redeliver {
            span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            queue_expires_at: ts(6)
        }),
        with("redeliver", "6", "0000000000000001")
    );
}

#[test]
fn a_continuation_that_keeps_the_attempt_live_or_names_a_time_beyond_the_range_is_refused() {
    let attempt = attempt();
    let beyond = ts(crate::ttl::MAX_EXACT_INTEGER + 1);

    assert_eq!(
        Completing::new(&attempt, &ok(), &Next::StopAndRetryAt(ts(5))).unwrap_err(),
        CompleteError::KeepsAttemptLive
    );
    assert_eq!(
        Completing::new(&attempt, &ok(), &Next::RetryAt(beyond)).unwrap_err(),
        CompleteError::Continuation(NextError::BeyondTimeRange { at: beyond })
    );
}

#[test]
fn a_malformed_declared_error_is_refused() {
    let attempt = attempt();
    let malformed = AttemptResult::AppError {
        err: AppErrorBlob(Bytes::from_static(&[0x0a, 0x05, b'a'])),
        retryable: false,
    };

    assert_eq!(
        Completing::new(&attempt, &malformed, &Next::Final).unwrap_err(),
        CompleteError::AppError(AppErrorBlobError::Undecodable)
    );
}

#[test]
fn a_refused_result_is_invalid() {
    assert_eq!(
        invalid_detail(BackendError::from(CompleteError::KeepsAttemptLive)),
        "a result ends its attempt, so its continuation cannot keep it live (Next::Stop, Next::StopAndRetryAt)"
    );
    assert_eq!(
        invalid_detail(BackendError::from(CompleteError::AppError(
            AppErrorBlobError::NoType
        ))),
        "an app error blob names no error type"
    );
}

fn completing() -> Completing<'static> {
    static ATTEMPT: std::sync::OnceLock<AttemptRef> = std::sync::OnceLock::new();
    Completing::new(ATTEMPT.get_or_init(attempt), &ok(), &Next::Final).unwrap()
}

fn moved_row(made: &str, left: &str, entered: &str) -> Value {
    Value::Array(vec![
        text(made),
        text(CREATE),
        Value::Int(1),
        Value::Int(MOVED_ADMITTED_AT),
        text(left),
        text(entered),
        Value::Array(vec![text("OK"), text("YES"), Value::Int(2), text("")]),
        Value::Array(vec![Value::Array(vec![
            text(""),
            Value::Int(2),
            text(CREATE),
            text(MOVED_GROUP),
            text("RUNNING"),
            text("ENDED"),
            Value::Array(vec![text("OK"), text("YES"), Value::Int(0), text("")]),
        ])]),
        Value::Array(vec![text("nothing")]),
        Value::Int(0),
        text(""),
    ])
}

#[test]
fn every_completion_has_its_reply() {
    let accepted = completing()
        .completion(Value::Array(vec![
            text("accepted"),
            text("1"),
            moved_row("new", "RUNNING", "COMPLETED"),
        ]))
        .unwrap();

    assert_eq!(
        accepted,
        Completion::Accepted {
            is_final: true,
            moved: Moved {
                made: Made::New,
                call: CallMove {
                    sampled: false,
                    trace_id: None,
                    led_to: LedTo::Nothing,
                    op: create(),
                    exchange_pattern: ExchangePattern::RequestResponse,
                    admitted_at: ts(MOVED_ADMITTED_AT),
                    left: CallState::Running,
                    entered: CallState::Completed,
                    outcome: Some(Outcome {
                        code: OutcomeCode::Ok.into(),
                        executed: Executed::Yes.into(),
                        attempts: 2,
                        call_id: CALL.to_owned(),
                        ..Outcome::default()
                    }),
                },
                attempts: vec![AttemptMove {
                    op: create(),
                    group: moved_group(),
                    attempt: attempt(),
                    left: AttemptPhase::Running,
                    entered: AttemptPhase::Ended,
                    outcome: Some(Outcome {
                        code: OutcomeCode::Ok.into(),
                        executed: Executed::Yes.into(),
                        ..Outcome::default()
                    }),
                }],
            },
        }
    );
    for (tag, expected) in [
        ("already_completed", Completion::AlreadyCompleted),
        ("gone", Completion::Gone),
    ] {
        assert_eq!(
            completing().completion(tagged(tag)).unwrap(),
            expected,
            "{tag}"
        );
    }
}

#[test]
fn a_replayed_completion_says_it_is_one() {
    let replayed = completing()
        .completion(Value::Array(vec![
            text("accepted"),
            text("1"),
            moved_row("replay", "COMPLETED", "COMPLETED"),
        ]))
        .unwrap();

    assert!(matches!(
        replayed,
        Completion::Accepted {
            is_final: true,
            moved: Moved {
                made: Made::Replay,
                ..
            }
        }
    ));
}

#[test]
fn an_accepted_completion_without_its_move_is_unexpected() {
    let error = completing()
        .completion(Value::Array(vec![text("accepted"), text("1")]))
        .unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "complete",
            expected: "an array",
            found: "nil".to_owned(),
        }
    );
}

#[test]
fn an_unknown_completion_reply_is_unexpected() {
    let error = completing().completion(tagged("lost")).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "complete",
            expected: "a known reply tag",
            found: "\"lost\"".to_owned(),
        }
    );
}

#[test]
fn a_completion_reply_with_more_fields_is_unexpected() {
    let error = completing()
        .completion(Value::Array(vec![text("gone"), text("extra")]))
        .unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "complete",
            expected: "no more fields",
            found: "bulk-string(<5 bytes>)".to_owned(),
        }
    );
}

#[test]
fn a_result_is_sent_with_the_size_it_counts_against_the_cache_limit() {
    let attempt = attempt();
    let blob = ostrel_gateway_proto::ostrel::gateway::v1::AppError {
        r#type: "acme.orders.v1.OutOfStock".to_owned(),
        retryable: false,
        ..ostrel_gateway_proto::ostrel::gateway::v1::AppError::default()
    };
    let encoded = prost::Message::encode_to_vec(&blob);
    let declared = AttemptResult::AppError {
        err: AppErrorBlob(Bytes::from(encoded.clone())),
        retryable: false,
    };
    let failed = AttemptResult::Failed {
        detail: "crashed".to_owned(),
        detail_code: String::new(),
    };

    for (result, size) in [
        (declared, encoded.len()),
        (failed, 0),
        (AttemptResult::Cancelled, 0),
    ] {
        let args = Completing::new(&attempt, &result, &Next::Final)
            .unwrap()
            .args();

        assert_eq!(
            args,
            ReportedResult::parse(&result)
                .unwrap()
                .push_args(ScriptArgs::new().text(CALL).text("").text(2))
                .text(size)
                .text("final")
                .text("")
                .text("")
        );
    }
}
