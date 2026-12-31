use ostrel_backend::types::{AttemptMove, AttemptPhase, CallMove, CallState, LedTo, Made, Moved};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use ostrel_backend::BackendError;

use super::*;
use crate::error::RedisBackendError;
use crate::test_support::{CREATE, MOVED_ADMITTED_AT, MOVED_GROUP, create, moved_group, ts};
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn call_id() -> CallId {
    CALL.parse().unwrap()
}

fn request(reason: &str) -> CancelRequest {
    CancelRequest {
        reason: reason.to_owned(),
        by: "client-a".to_owned(),
    }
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

#[cfg(feature = "step-log")]
#[test]
fn a_cancel_of_a_call_is_traced_by_the_call_and_a_cancel_by_idempotency_key_by_none() {
    let request = request("caller gave up");
    let by_call = Cancelling::new(&CallSelector::CallId(call_id()), &request).unwrap();
    let by_key = Cancelling::new(
        &CallSelector::IdempotencyKey {
            op: "acme.orders.v1.Orders/Create".parse().unwrap(),
            scope: "tenant-a".to_owned(),
            key: "k-1".to_owned(),
        },
        &request,
    )
    .unwrap();

    assert_eq!(by_call.args().step_ids(), [CALL]);
    assert_eq!(by_key.args().step_ids(), Vec::<String>::new());
}

fn result_of(reply: Value) -> Result<CancelResult> {
    Cancelling::result(reply)
}

#[test]
fn a_cancel_is_sent_with_its_call_reason_requester_and_the_outcome_it_brings() {
    let request = request("caller gave up");

    let cancelling = Cancelling::new(&CallSelector::CallId(call_id()), &request).unwrap();

    assert_eq!(
        cancelling.args(),
        ScriptArgs::new()
            .text("call")
            .text(CALL)
            .text("caller gave up")
            .text("client-a")
            .text("CANCELLED")
    );
}

#[test]
fn a_reason_of_256_characters_is_accepted_and_one_more_is_refused() {
    let longest = request(&"é".repeat(256));
    let too_long = request(&"é".repeat(257));
    let selector = CallSelector::CallId(call_id());

    assert_eq!(
        Cancelling::new(&selector, &longest).map(|cancelling| cancelling.args()),
        Ok(ScriptArgs::new()
            .text("call")
            .text(CALL)
            .text("é".repeat(256))
            .text("client-a")
            .text("CANCELLED"))
    );
    assert_eq!(
        Cancelling::new(&selector, &too_long).unwrap_err(),
        CancelReasonError::TooLong { characters: 257 }
    );
}

#[test]
fn a_reason_too_long_is_an_invalid_request_saying_why() {
    let BackendError::Invalid { detail } =
        BackendError::from(CancelReasonError::TooLong { characters: 257 })
    else {
        panic!("expected an invalid request");
    };

    assert_eq!(detail, "a cancel reason has 257 characters, more than 256");
}

#[test]
fn a_call_selected_by_idempotency_key_is_named_by_its_record() {
    let request = request("caller gave up");
    let selector = CallSelector::IdempotencyKey {
        op: "acme.orders.v1.Orders/Create".parse().unwrap(),
        scope: "tenant-a".to_owned(),
        key: "key-1".to_owned(),
    };
    let record = DedupLookup::new(
        &"acme.orders.v1.Orders/Create".parse().unwrap(),
        "tenant-a",
        "key-1",
    );

    let cancelling = Cancelling::new(&selector, &request).unwrap();

    assert_eq!(
        cancelling.args(),
        ScriptArgs::new()
            .text("record")
            .text(record.name())
            .text("caller gave up")
            .text("client-a")
            .text("CANCELLED")
    );
}

#[test]
fn a_reason_too_long_is_refused_whatever_the_selector() {
    let too_long = request(&"é".repeat(257));
    let selector = CallSelector::IdempotencyKey {
        op: "acme.orders.v1.Orders/Create".parse().unwrap(),
        scope: "tenant-a".to_owned(),
        key: "key-1".to_owned(),
    };

    assert_eq!(
        Cancelling::new(&selector, &too_long).unwrap_err(),
        CancelReasonError::TooLong { characters: 257 }
    );
}

#[test]
fn an_unknown_call_is_not_found() {
    assert_eq!(
        result_of(Value::Array(vec![text("not_found")])).unwrap(),
        CancelResult::NotFound
    );
}

fn moved_row(made: &str, left: &str, entered: &str, outcome: Value, attempts: Vec<Value>) -> Value {
    Value::Array(vec![
        text(made),
        text(CREATE),
        Value::Int(1),
        Value::Int(MOVED_ADMITTED_AT),
        text(left),
        text(entered),
        outcome,
        Value::Array(attempts),
        Value::Array(vec![text("nothing")]),
        Value::Int(0),
        text(""),
    ])
}

fn stopping_attempt(left: &str, entered: &str) -> Value {
    Value::Array(vec![
        text(""),
        Value::Int(1),
        text(CREATE),
        text(MOVED_GROUP),
        text(left),
        text(entered),
        Value::Array(Vec::new()),
    ])
}

fn moved(
    made: Made,
    left: CallState,
    entered: CallState,
    phases: &[(AttemptPhase, AttemptPhase)],
) -> Moved {
    Moved {
        made,
        call: CallMove {
            sampled: false,
            trace_id: None,
            led_to: LedTo::Nothing,
            op: create(),
            exchange_pattern: ExchangePattern::RequestResponse,
            admitted_at: ts(MOVED_ADMITTED_AT),
            left,
            entered,
            outcome: None,
        },
        attempts: phases
            .iter()
            .map(|(left, entered)| AttemptMove {
                op: create(),
                group: moved_group(),
                attempt: AttemptRef {
                    call_id: call_id(),
                    branch: Branch::Unicast,
                    attempt: AttemptNumber::try_from(1).unwrap(),
                },
                left: *left,
                entered: *entered,
                outcome: None,
            })
            .collect(),
    }
}

#[test]
fn a_running_call_is_stopping_and_says_what_stopped() {
    let reply = Value::Array(vec![
        text("stopping"),
        text(CALL),
        moved_row(
            "new",
            "RUNNING",
            "RUNNING",
            Value::Array(Vec::new()),
            vec![stopping_attempt("RUNNING", "STOPPING")],
        ),
    ]);

    assert_eq!(
        result_of(reply).unwrap(),
        CancelResult::Stopping {
            call_id: call_id(),
            moved: moved(
                Made::New,
                CallState::Running,
                CallState::Running,
                &[(AttemptPhase::Running, AttemptPhase::Stopping)]
            ),
        }
    );
}

#[test]
fn a_cancel_sent_again_to_a_stopping_call_is_a_replay() {
    let reply = Value::Array(vec![
        text("stopping"),
        text(CALL),
        moved_row(
            "replay",
            "RUNNING",
            "RUNNING",
            Value::Array(Vec::new()),
            vec![stopping_attempt("STOPPING", "STOPPING")],
        ),
    ]);

    assert_eq!(
        result_of(reply).unwrap(),
        CancelResult::Stopping {
            call_id: call_id(),
            moved: moved(
                Made::Replay,
                CallState::Running,
                CallState::Running,
                &[(AttemptPhase::Stopping, AttemptPhase::Stopping)]
            ),
        }
    );
}

#[test]
fn a_finished_call_returns_its_outcome_naming_the_call() {
    let cancelled_row =
        || Value::Array(vec![text("CANCELLED"), text("NO"), Value::Int(1), text("")]);
    let cancelled = Outcome {
        code: OutcomeCode::Cancelled.into(),
        executed: Executed::No.into(),
        attempts: 1,
        call_id: CALL.to_owned(),
        ..Outcome::default()
    };
    let reply = Value::Array(vec![
        text("finished"),
        text(CALL),
        cancelled_row(),
        moved_row("new", "QUEUED", "COMPLETED", cancelled_row(), Vec::new()),
    ]);

    assert_eq!(
        result_of(reply).unwrap(),
        CancelResult::Finished {
            call_id: call_id(),
            outcome: cancelled.clone(),
            moved: Moved {
                made: Made::New,
                call: CallMove {
                    sampled: false,
                    trace_id: None,
                    led_to: LedTo::Nothing,
                    op: create(),
                    exchange_pattern: ExchangePattern::RequestResponse,
                    admitted_at: ts(MOVED_ADMITTED_AT),
                    left: CallState::Queued,
                    entered: CallState::Completed,
                    outcome: Some(cancelled),
                },
                attempts: Vec::new(),
            },
        }
    );
}

#[test]
fn a_finished_call_without_an_outcome_is_unexpected() {
    let reply = Value::Array(vec![text("finished"), text(CALL), Value::Array(Vec::new())]);

    let error = result_of(reply).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "cancel",
            expected: "the outcome of a finished call",
            found: "array(<0 items>)".to_owned(),
        }
    );
}

#[test]
fn an_unknown_cancel_reply_is_unexpected() {
    let error = result_of(Value::Array(vec![text("ignored")])).unwrap_err();

    assert_eq!(
        internal(&error),
        &RedisBackendError::UnexpectedReply {
            script: "cancel",
            expected: "a known reply tag",
            found: "\"ignored\"".to_owned(),
        }
    );
}
