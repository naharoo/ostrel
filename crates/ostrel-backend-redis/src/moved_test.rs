use ostrel_backend::BackendError;
use ostrel_backend::types::{AttemptMove, AttemptPhase, CallMove, CallState, LedTo, Made};
use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, GroupName, OpId,
};
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, Executed, Outcome, OutcomeCode};
use ostrel_proto::ostrel::internal::v1::CallRecordInit;
use ostrel_values::Ts;
use prost::Message;
use redis::Value;

use super::*;
use crate::error::RedisBackendError;
use crate::scripts::ScriptName;

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const OP: &str = "acme.billing.v1.Invoices/Issue";
const GROUP: &str = "billing-eu";
const ADMITTED_AT: i64 = 1_234;

fn call_id() -> CallId {
    CALL.parse().unwrap()
}

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn row(values: Vec<Value>) -> Value {
    Value::Array(values)
}

fn outcome_row(code: &str, executed: &str, attempts: i64) -> Value {
    row(vec![
        text(code),
        text(executed),
        Value::Int(attempts),
        text(""),
    ])
}

fn nothing_row() -> Value {
    row(vec![text("nothing")])
}

fn attempt_row(left: &str, entered: &str, outcome: Value) -> Value {
    row(vec![
        text(""),
        Value::Int(1),
        text(OP),
        text(GROUP),
        text(left),
        text(entered),
        outcome,
    ])
}

fn reply_of(moved: Value) -> Fields {
    Fields::new(ScriptName::Complete, Value::Array(vec![moved])).unwrap()
}

fn unexpected(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

fn op() -> OpId {
    OP.parse().unwrap()
}

fn group() -> GroupName {
    GROUP.parse().unwrap()
}

fn admitted_at() -> Ts {
    Ts::try_from(ADMITTED_AT).unwrap()
}

fn attempt_ref() -> AttemptRef {
    AttemptRef {
        call_id: call_id(),
        branch: Branch::Unicast,
        attempt: AttemptNumber::try_from(1).unwrap(),
    }
}

fn row_leading_to(led_to: Value) -> Value {
    row_sampled_by(led_to, 0)
}

fn row_sampled_by(led_to: Value, sampled: i64) -> Value {
    row_traced_by(led_to, sampled, "")
}

fn row_traced_by(led_to: Value, sampled: i64, trace_id: &str) -> Value {
    row(vec![
        text("new"),
        text(OP),
        Value::Int(2),
        Value::Int(ADMITTED_AT),
        text("RUNNING"),
        text("BACKOFF"),
        row(Vec::new()),
        row(Vec::new()),
        led_to,
        Value::Int(sampled),
        text(trace_id),
    ])
}

#[test]
fn a_move_that_led_to_a_retry_names_the_outcome_of_the_attempt_retried() {
    let mut reply = reply_of(row_leading_to(row(vec![
        text("retry"),
        outcome_row("RESPONDER_LOST", "UNKNOWN", 3),
        Value::Int(2),
        Value::Int(7),
    ])));

    let moved = moved(&mut reply, call_id()).unwrap();

    assert_eq!(
        moved.call.led_to,
        LedTo::Retry {
            outcome: Outcome {
                code: OutcomeCode::ResponderLost.into(),
                executed: Executed::Unknown.into(),
                attempts: 3,
                ..Outcome::default()
            },
            attempt: AttemptNumber::try_from(2).unwrap(),
            at: Ts::try_from(7).unwrap(),
        }
    );
    reply.finish().unwrap();
}

#[test]
fn a_move_that_led_to_a_redelivery_names_its_group() {
    let mut reply = reply_of(row_leading_to(row(vec![text("redelivery"), text(GROUP)])));

    let moved = moved(&mut reply, call_id()).unwrap();

    assert_eq!(moved.call.led_to, LedTo::Redelivery { group: group() });
}

#[test]
fn a_move_names_whether_the_trace_of_its_call_is_sampled() {
    for (sampled, expected) in [(0, false), (1, true)] {
        let mut reply = reply_of(row_sampled_by(nothing_row(), sampled));

        let moved = moved(&mut reply, call_id()).unwrap();

        assert_eq!(moved.call.sampled, expected, "{sampled}");
        reply.finish().unwrap();
    }
}

#[test]
fn a_move_names_the_trace_id_of_its_call_and_an_empty_one_is_none() {
    for (trace_id, expected) in [
        (
            "0af7651916cd43dd8448eb211c80319c",
            Some("0af7651916cd43dd8448eb211c80319c".to_owned()),
        ),
        ("", None),
    ] {
        let mut reply = reply_of(row_traced_by(nothing_row(), 1, trace_id));

        let moved = moved(&mut reply, call_id()).unwrap();

        assert_eq!(moved.call.trace_id, expected, "{trace_id:?}");
    }
}

#[test]
fn a_move_that_names_another_number_for_sampled_is_unexpected() {
    let mut reply = reply_of(row_sampled_by(nothing_row(), 2));

    let error = moved(&mut reply, call_id()).unwrap_err();

    assert_eq!(
        unexpected(&error),
        &RedisBackendError::UnexpectedReply {
            script: "complete",
            expected: "0 or 1 for whether the trace is sampled",
            found: "int(2)".to_owned(),
        }
    );
}

#[test]
fn a_move_that_led_to_nothing_names_nothing() {
    let mut reply = reply_of(row_leading_to(nothing_row()));

    let moved = moved(&mut reply, call_id()).unwrap();

    assert_eq!(moved.call.led_to, LedTo::Nothing);
}

#[test]
fn a_retry_that_names_no_outcome_is_unexpected() {
    let mut reply = reply_of(row_leading_to(row(vec![text("retry"), row(Vec::new())])));

    let error = moved(&mut reply, call_id()).unwrap_err();

    assert_eq!(
        unexpected(&error),
        &RedisBackendError::UnexpectedReply {
            script: "complete",
            expected: "the outcome of the attempt retried",
            found: "nil".to_owned(),
        }
    );
}

#[test]
fn a_tag_of_what_the_attempt_led_to_that_is_not_known_is_unexpected() {
    let mut reply = reply_of(row_leading_to(row(vec![text("abandon")])));

    let error = moved(&mut reply, call_id()).unwrap_err();

    assert_eq!(
        unexpected(&error),
        &RedisBackendError::UnexpectedReply {
            script: "complete",
            expected: "a known reply tag",
            found: "\"abandon\"".to_owned(),
        }
    );
}

#[test]
fn a_redelivery_that_names_no_group_is_unexpected() {
    let mut reply = reply_of(row_leading_to(row(vec![text("redelivery")])));

    let error = moved(&mut reply, call_id()).unwrap_err();

    assert_eq!(
        unexpected(&error),
        &RedisBackendError::UnexpectedReply {
            script: "complete",
            expected: "a string",
            found: "nil".to_owned(),
        }
    );
}

#[test]
fn a_move_that_ended_a_call_and_its_attempt_names_both_outcomes() {
    let mut reply = reply_of(row(vec![
        text("new"),
        text(OP),
        Value::Int(2),
        Value::Int(ADMITTED_AT),
        text("RUNNING"),
        text("COMPLETED"),
        outcome_row("OK", "YES", 1),
        row(vec![attempt_row(
            "RUNNING",
            "ENDED",
            outcome_row("OK", "YES", 0),
        )]),
        nothing_row(),
        Value::Int(0),
        text(""),
    ]));

    let moved = moved(&mut reply, call_id()).unwrap();

    assert_eq!(
        moved,
        Moved {
            made: Made::New,
            call: CallMove {
                sampled: false,
                trace_id: None,
                led_to: LedTo::Nothing,
                op: op(),
                exchange_pattern: ExchangePattern::RequestStream,
                admitted_at: admitted_at(),
                left: CallState::Running,
                entered: CallState::Completed,
                outcome: Some(Outcome {
                    code: OutcomeCode::Ok.into(),
                    executed: Executed::Yes.into(),
                    attempts: 1,
                    call_id: CALL.to_owned(),
                    ..Outcome::default()
                }),
            },
            attempts: vec![AttemptMove {
                attempt: attempt_ref(),
                op: op(),
                group: group(),
                left: AttemptPhase::Running,
                entered: AttemptPhase::Ended,
                outcome: Some(Outcome {
                    code: OutcomeCode::Ok.into(),
                    executed: Executed::Yes.into(),
                    ..Outcome::default()
                }),
            }],
        }
    );
    reply.finish().unwrap();
}

#[test]
fn a_move_that_started_an_attempt_stopping_has_no_outcome() {
    let mut reply = reply_of(row(vec![
        text("new"),
        text(OP),
        Value::Int(2),
        Value::Int(ADMITTED_AT),
        text("RUNNING"),
        text("RUNNING"),
        row(Vec::new()),
        row(vec![attempt_row("RUNNING", "STOPPING", row(Vec::new()))]),
        nothing_row(),
        Value::Int(0),
        text(""),
    ]));

    let moved = moved(&mut reply, call_id()).unwrap();

    assert_eq!(moved.call.outcome, None);
    assert_eq!(
        moved.attempts,
        vec![AttemptMove {
            attempt: attempt_ref(),
            op: op(),
            group: group(),
            left: AttemptPhase::Running,
            entered: AttemptPhase::Stopping,
            outcome: None,
        }]
    );
}

#[test]
fn a_replay_is_read_as_a_replay_without_attempts() {
    let mut reply = reply_of(row(vec![
        text("replay"),
        text(OP),
        Value::Int(2),
        Value::Int(ADMITTED_AT),
        text("COMPLETED"),
        text("COMPLETED"),
        outcome_row("CANCELLED", "NO", 1),
        row(Vec::new()),
        nothing_row(),
        Value::Int(0),
        text(""),
    ]));

    let moved = moved(&mut reply, call_id()).unwrap();

    assert_eq!(moved.made, Made::Replay);
    assert_eq!(moved.call.left, CallState::Completed);
    assert_eq!(moved.call.entered, CallState::Completed);
    assert_eq!(moved.attempts, Vec::new());
}

#[test]
fn every_call_state_and_attempt_phase_has_its_name() {
    for (name, state) in [
        ("ADMITTED", CallState::Admitted),
        ("WAITING", CallState::Waiting),
        ("QUEUED", CallState::Queued),
        ("RUNNING", CallState::Running),
        ("BACKOFF", CallState::Backoff),
        ("COMPLETED", CallState::Completed),
    ] {
        let mut reply = reply_of(row(vec![
            text("new"),
            text(OP),
            Value::Int(2),
            Value::Int(ADMITTED_AT),
            text(name),
            text(name),
            row(Vec::new()),
            row(Vec::new()),
            nothing_row(),
            Value::Int(0),
            text(""),
        ]));
        assert_eq!(moved(&mut reply, call_id()).unwrap().call.left, state);
    }
    for (name, phase) in [
        ("RUNNING", AttemptPhase::Running),
        ("STOPPING", AttemptPhase::Stopping),
        ("ENDED", AttemptPhase::Ended),
    ] {
        let mut reply = reply_of(row(vec![
            text("new"),
            text(OP),
            Value::Int(2),
            Value::Int(ADMITTED_AT),
            text("RUNNING"),
            text("RUNNING"),
            row(Vec::new()),
            row(vec![attempt_row(name, name, row(Vec::new()))]),
            nothing_row(),
            Value::Int(0),
            text(""),
        ]));
        assert_eq!(
            moved(&mut reply, call_id()).unwrap().attempts[0].left,
            phase
        );
    }
}

#[test]
fn an_unknown_made_tag_is_unexpected() {
    let mut reply = reply_of(row(vec![
        text("twice"),
        text(OP),
        Value::Int(2),
        Value::Int(ADMITTED_AT),
        text("RUNNING"),
        text("RUNNING"),
        row(Vec::new()),
        row(Vec::new()),
        nothing_row(),
        Value::Int(0),
        text(""),
    ]));

    let error = moved(&mut reply, call_id()).unwrap_err();

    assert_eq!(
        unexpected(&error),
        &RedisBackendError::UnexpectedReply {
            script: "complete",
            expected: "a known reply tag",
            found: "\"twice\"".to_owned(),
        }
    );
}

#[test]
fn an_unknown_call_state_is_unexpected() {
    let mut reply = reply_of(row(vec![
        text("new"),
        text(OP),
        Value::Int(2),
        Value::Int(ADMITTED_AT),
        text("PAUSED"),
        text("RUNNING"),
        row(Vec::new()),
        row(Vec::new()),
        nothing_row(),
        Value::Int(0),
        text(""),
    ]));

    let error = moved(&mut reply, call_id()).unwrap_err();

    assert_eq!(
        unexpected(&error),
        &RedisBackendError::UnexpectedReply {
            script: "complete",
            expected: "a call state",
            found: "\"PAUSED\"".to_owned(),
        }
    );
}

#[test]
fn an_unknown_attempt_phase_is_unexpected() {
    let mut reply = reply_of(row(vec![
        text("new"),
        text(OP),
        Value::Int(2),
        Value::Int(ADMITTED_AT),
        text("RUNNING"),
        text("RUNNING"),
        row(Vec::new()),
        row(vec![attempt_row("PAUSED", "ENDED", row(Vec::new()))]),
        nothing_row(),
        Value::Int(0),
        text(""),
    ]));

    let error = moved(&mut reply, call_id()).unwrap_err();

    assert_eq!(
        unexpected(&error),
        &RedisBackendError::UnexpectedReply {
            script: "complete",
            expected: "an attempt phase",
            found: "\"PAUSED\"".to_owned(),
        }
    );
}

#[test]
fn a_move_with_more_fields_than_it_has_is_unexpected() {
    let mut reply = reply_of(row(vec![
        text("new"),
        text(OP),
        Value::Int(2),
        Value::Int(ADMITTED_AT),
        text("RUNNING"),
        text("RUNNING"),
        row(Vec::new()),
        row(Vec::new()),
        nothing_row(),
        Value::Int(0),
        text(""),
        text("extra"),
    ]));

    let error = moved(&mut reply, call_id()).unwrap_err();

    assert_eq!(
        unexpected(&error),
        &RedisBackendError::UnexpectedReply {
            script: "complete",
            expected: "no more fields",
            found: "bulk-string(<5 bytes>)".to_owned(),
        }
    );
}

#[test]
fn a_move_that_is_not_an_array_is_unexpected() {
    let mut reply = reply_of(text("new"));

    let error = moved(&mut reply, call_id()).unwrap_err();

    assert_eq!(
        unexpected(&error),
        &RedisBackendError::UnexpectedReply {
            script: "complete",
            expected: "an array",
            found: "bulk-string(<3 bytes>)".to_owned(),
        }
    );
}

#[test]
fn an_exchange_pattern_no_call_has_is_unexpected() {
    for code in [0, 9, -1] {
        let mut reply = reply_of(row(vec![
            text("new"),
            text(OP),
            Value::Int(code),
            Value::Int(ADMITTED_AT),
            text("RUNNING"),
            text("RUNNING"),
            row(Vec::new()),
            row(Vec::new()),
            nothing_row(),
            Value::Int(0),
            text(""),
        ]));

        let error = moved(&mut reply, call_id()).unwrap_err();

        assert_eq!(
            unexpected(&error),
            &RedisBackendError::UnexpectedReply {
                script: "complete",
                expected: "an exchange pattern",
                found: format!("int({code})"),
            },
            "exchange pattern {code}"
        );
    }
}

fn row_of_a_call_without_a_stored_pattern(record: Value) -> Value {
    row(vec![
        text("new"),
        text(OP),
        record,
        Value::Int(ADMITTED_AT),
        text("RUNNING"),
        text("RUNNING"),
        row(Vec::new()),
        row(Vec::new()),
        nothing_row(),
        Value::Int(0),
        text(""),
    ])
}

fn stored_record(exchange_pattern: i32) -> Vec<u8> {
    CallRecordInit {
        exchange_pattern,
        ..CallRecordInit::default()
    }
    .encode_to_vec()
}

#[test]
fn a_call_stored_without_its_pattern_names_the_pattern_of_its_record() {
    for pattern in [
        ExchangePattern::RequestResponse,
        ExchangePattern::RequestStream,
        ExchangePattern::StreamRequest,
        ExchangePattern::Channel,
    ] {
        let mut reply = reply_of(row_of_a_call_without_a_stored_pattern(Value::BulkString(
            stored_record(pattern.into()),
        )));

        let moved = moved(&mut reply, call_id()).unwrap();

        assert_eq!(moved.call.exchange_pattern, pattern);
    }
}

#[test]
fn a_call_stored_without_its_pattern_whose_record_names_none_is_unexpected() {
    for code in [0, 9] {
        let mut reply = reply_of(row_of_a_call_without_a_stored_pattern(Value::BulkString(
            stored_record(code),
        )));

        let error = moved(&mut reply, call_id()).unwrap_err();

        assert_eq!(
            unexpected(&error),
            &RedisBackendError::UnexpectedReply {
                script: "complete",
                expected: "an exchange pattern",
                found: format!("int({code})"),
            },
            "exchange pattern {code}"
        );
    }
}

#[test]
fn a_call_stored_without_its_pattern_whose_record_is_not_a_record_is_unexpected() {
    let garbage = vec![0xff, 0xff, 0xff];
    let mut reply = reply_of(row_of_a_call_without_a_stored_pattern(Value::BulkString(
        garbage.clone(),
    )));

    let error = moved(&mut reply, call_id()).unwrap_err();

    assert_eq!(
        unexpected(&error),
        &RedisBackendError::UnexpectedReply {
            script: "complete",
            expected: "an encoded ostrel.internal.v1.CallRecordInit",
            found: format!("bulk-string(<{} bytes>)", garbage.len()),
        }
    );
}

#[test]
fn an_op_that_is_not_an_op_id_is_unexpected() {
    let mut reply = reply_of(row(vec![
        text("new"),
        text("not an op"),
        Value::Int(2),
        Value::Int(ADMITTED_AT),
        text("RUNNING"),
        text("RUNNING"),
        row(Vec::new()),
        row(Vec::new()),
        nothing_row(),
        Value::Int(0),
        text(""),
    ]));

    let error = moved(&mut reply, call_id()).unwrap_err();

    assert!(
        matches!(
            unexpected(&error),
            RedisBackendError::UnexpectedReply { expected, .. } if expected.ends_with("OpId")
        ),
        "{error:?}"
    );
}
