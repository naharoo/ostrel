use ostrel_backend::BackendError;
use ostrel_backend::types::{CallMove, CallState, LedTo, Made, Moved, Transition};
use ostrel_gateway_proto::identifiers::CallId;
use redis::Value;

use super::*;
use crate::error::RedisBackendError;
use crate::scripts::ScriptArgs;
use crate::test_support::{CREATE, MOVED_ADMITTED_AT, create, ts};
use crate::ttl::MAX_EXACT_INTEGER;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn call_id() -> CallId {
    CALL.parse().unwrap()
}

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn internal(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

fn applied(made: &str, left: &str) -> Value {
    Value::Array(vec![
        text("applied"),
        Value::Array(vec![
            text(made),
            text(CREATE),
            Value::Int(1),
            Value::Int(MOVED_ADMITTED_AT),
            text(left),
            text("WAITING"),
            Value::Array(Vec::new()),
            Value::Array(Vec::new()),
            Value::Array(vec![text("nothing")]),
            Value::Int(0),
            text(""),
        ]),
    ])
}

#[test]
fn a_wait_sends_the_call_the_end_of_the_wait_and_when_its_entry_is_due() {
    assert_eq!(
        Waiting::new(call_id(), ts(9_000), None).unwrap().args(),
        ScriptArgs::new().text(CALL).text(9_000).text(9_000)
    );
    assert_eq!(
        Waiting::new(call_id(), ts(9_000), Some(ts(4_000)))
            .unwrap()
            .args(),
        ScriptArgs::new().text(CALL).text(9_000).text(4_000)
    );
}

#[test]
fn a_recheck_after_the_end_of_the_wait_is_rejected() {
    assert_eq!(
        Waiting::new(call_id(), ts(9_000), Some(ts(9_001))),
        Err(WaitError::RecheckAfterEnd {
            call_id: call_id(),
            until: ts(9_000),
            recheck_at: ts(9_001),
        })
    );
    assert!(Waiting::new(call_id(), ts(9_000), Some(ts(9_000))).is_ok());
}

#[test]
fn an_end_of_the_wait_beyond_the_backend_time_range_is_rejected() {
    assert!(Waiting::new(call_id(), ts(MAX_EXACT_INTEGER), None).is_ok());
    assert_eq!(
        Waiting::new(call_id(), ts(MAX_EXACT_INTEGER + 1), None),
        Err(WaitError::UntilBeyondRange {
            call_id: call_id(),
            until: ts(MAX_EXACT_INTEGER + 1),
        })
    );
}

#[test]
fn a_rejected_wait_is_an_invalid_request_saying_why() {
    let cases = [
        (
            WaitError::RecheckAfterEnd {
                call_id: call_id(),
                until: ts(9_000),
                recheck_at: ts(9_001),
            },
            format!("the re-check 9001 of call {CALL} is after the end of its wait 9000"),
        ),
        (
            WaitError::UntilBeyondRange {
                call_id: call_id(),
                until: ts(MAX_EXACT_INTEGER + 1),
            },
            format!(
                "the end 9007199254740993 of the wait of call {CALL} is beyond the backend time range"
            ),
        ),
        (
            WaitError::BeyondDeadline {
                call_id: call_id(),
                until: ts(9_000),
                deadline: ts(8_000),
            },
            format!("the wait of call {CALL} ends at 9000, after its deadline 8000"),
        ),
    ];

    for (error, detail) in cases {
        let rejected = BackendError::from(error);
        let BackendError::Invalid { detail: found } = &rejected else {
            panic!("expected an invalid request, got {rejected:?}");
        };
        assert_eq!(found, &detail);
    }
}

#[test]
fn reads_what_the_script_made_or_that_the_call_has_moved_on() {
    let waiting = Waiting::new(call_id(), ts(9_000), None).unwrap();

    for (reply, made, left, left_state) in [
        (
            applied("new", "ADMITTED"),
            Made::New,
            "ADMITTED",
            CallState::Admitted,
        ),
        (
            applied("new", "WAITING"),
            Made::New,
            "WAITING",
            CallState::Waiting,
        ),
        (
            applied("replay", "WAITING"),
            Made::Replay,
            "WAITING",
            CallState::Waiting,
        ),
    ] {
        assert_eq!(
            waiting.transition(reply).unwrap(),
            Transition::Applied(Moved {
                made,
                call: CallMove {
                    sampled: false,
                    trace_id: None,
                    led_to: LedTo::Nothing,
                    op: create(),
                    exchange_pattern: ExchangePattern::RequestResponse,
                    admitted_at: ts(MOVED_ADMITTED_AT),
                    left: left_state,
                    entered: CallState::Waiting,
                    outcome: None,
                },
                attempts: Vec::new(),
            }),
            "{left}"
        );
    }
    assert_eq!(
        waiting
            .transition(Value::Array(vec![text("stale")]))
            .unwrap(),
        Transition::Stale
    );
}

#[test]
fn a_wait_past_the_deadline_the_script_found_is_an_invalid_request() {
    let waiting = Waiting::new(call_id(), ts(9_000), None).unwrap();

    let error = waiting
        .transition(Value::Array(vec![
            text("beyond_deadline"),
            Value::Int(8_000),
        ]))
        .unwrap_err();

    let BackendError::Invalid { detail } = error else {
        panic!("expected an invalid request, got {error:?}");
    };
    assert_eq!(
        detail,
        format!("the wait of call {CALL} ends at 9000, after its deadline 8000")
    );
}

#[test]
fn an_unknown_wait_reply_is_unexpected() {
    let waiting = Waiting::new(call_id(), ts(9_000), None).unwrap();

    let error = waiting
        .transition(Value::Array(vec![text("queued")]))
        .unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "wait",
            expected: "a known reply tag",
            found: "\"queued\"".to_owned(),
        }
    );
}
