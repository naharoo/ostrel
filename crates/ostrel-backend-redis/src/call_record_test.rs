use std::collections::BTreeMap;

use ostrel_backend::types::{AttemptRecord, BranchRecord, SessionId};
use ostrel_proto::identifiers::{AttemptNumber, Branch};
use ostrel_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use ostrel_proto::ostrel::internal::v1::CallRecordInit;
use prost::Message as _;

use super::*;
use crate::error::RedisBackendError;
use crate::test_support::{sample_call, ts};

const REG: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const NODE: &str = "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn texts(values: &[&str]) -> Value {
    Value::Array(values.iter().map(|value| text(value)).collect())
}

fn internal(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

fn assert_unexpected(error: &BackendError, expected: &'static str, found: &str) {
    assert_eq!(
        internal(error),
        &RedisBackendError::UnexpectedReply {
            script: "call",
            expected,
            found: found.to_owned(),
        }
    );
}

fn no_outcome() -> Value {
    Value::Array(Vec::new())
}

fn deadline_exceeded(attempts: i64) -> Value {
    Value::Array(vec![
        text("DEADLINE_EXCEEDED"),
        text("NO"),
        Value::Int(attempts),
    ])
}

fn attempt_row() -> Value {
    Value::Array(vec![
        Value::Int(1),
        text("default"),
        text(REG),
        text("s1"),
        text(NODE),
        texts(&["zone", "a", "rack", "7"]),
        Value::Int(2_000),
        Value::Int(32_000),
    ])
}

fn branch_row(state: &str, outcome: Value, attempts: Vec<Value>) -> Value {
    Value::Array(vec![
        text(""),
        text(state),
        Value::Int(1),
        Value::Int(0),
        Value::Int(0),
        outcome,
        Value::Array(attempts),
    ])
}

fn call_reply(record: &CallRecordInit, state: &str, outcome: Value, branch: Value) -> Value {
    Value::Array(vec![
        text("call"),
        Value::BulkString(record.encode_to_vec()),
        Value::Int(1_000),
        Value::Int(61_000_000),
        text(state),
        outcome,
        Value::Array(vec![branch]),
    ])
}

fn record_of(record: &CallRecordInit, state: CallState, branch: BranchRecord) -> CallRecord {
    CallRecord {
        init: record.clone(),
        dedup: None,
        admitted_at: ts(1_000),
        deadline: ts(61_000_000),
        wait_until: None,
        state,
        cancel: None,
        collect: None,
        branches: vec![branch],
        decided_outcome: None,
        progress: None,
        outcome: None,
        expires_at: None,
    }
}

fn unicast_branch(state: CallState) -> BranchRecord {
    BranchRecord {
        branch: Branch::Unicast,
        state,
        current_attempt: AttemptNumber::FIRST,
        retries: 0,
        redeliveries: 0,
        pending_outcome: None,
        outcome: None,
        attempts: Vec::new(),
    }
}

#[test]
fn a_call_never_admitted_is_absent() {
    assert_eq!(
        stored_call(Value::Array(vec![text("absent")])).unwrap(),
        None
    );
}

#[test]
fn reads_an_admitted_call_with_its_unicast_branch() {
    let record = sample_call().record;

    let stored = stored_call(call_reply(
        &record,
        "ADMITTED",
        no_outcome(),
        branch_row("ADMITTED", no_outcome(), Vec::new()),
    ))
    .unwrap();

    assert_eq!(
        stored,
        Some(record_of(
            &record,
            CallState::Admitted,
            unicast_branch(CallState::Admitted)
        ))
    );
}

#[test]
fn reads_the_claimed_attempts_of_a_branch() {
    let record = sample_call().record;

    let stored = stored_call(call_reply(
        &record,
        "RUNNING",
        no_outcome(),
        branch_row("RUNNING", no_outcome(), vec![attempt_row()]),
    ))
    .unwrap();

    let attempt = AttemptRecord {
        attempt: AttemptNumber::FIRST,
        group: "default".parse().unwrap(),
        reg_id: REG.parse().unwrap(),
        session_id: SessionId::try_from("s1").unwrap(),
        node_id: NODE.parse().unwrap(),
        labels: BTreeMap::from([
            ("rack".to_owned(), "7".to_owned()),
            ("zone".to_owned(), "a".to_owned()),
        ]),
        claimed_at: ts(2_000),
        lease_expires_at: ts(32_000),
        stopping: None,
        outcome: None,
        ended_at: None,
    };
    assert_eq!(
        stored,
        Some(record_of(
            &record,
            CallState::Running,
            BranchRecord {
                attempts: vec![attempt],
                ..unicast_branch(CallState::Running)
            }
        ))
    );
}

#[test]
fn reads_the_outcome_of_a_completed_call_and_its_branch_naming_the_call() {
    let record = sample_call().record;

    let stored = stored_call(call_reply(
        &record,
        "COMPLETED",
        deadline_exceeded(1),
        branch_row("COMPLETED", deadline_exceeded(1), Vec::new()),
    ))
    .unwrap();

    let outcome = Outcome {
        code: OutcomeCode::DeadlineExceeded.into(),
        executed: Executed::No.into(),
        attempts: 1,
        call_id: record.call_id.clone(),
        ..Outcome::default()
    };
    assert_eq!(
        stored,
        Some(CallRecord {
            outcome: Some(outcome.clone()),
            ..record_of(
                &record,
                CallState::Completed,
                BranchRecord {
                    outcome: Some(outcome),
                    ..unicast_branch(CallState::Completed)
                }
            )
        })
    );
}

#[test]
fn every_call_state_has_its_stored_name() {
    for (name, state) in [
        ("ADMITTED", CallState::Admitted),
        ("WAITING", CallState::Waiting),
        ("QUEUED", CallState::Queued),
        ("RUNNING", CallState::Running),
        ("BACKOFF", CallState::Backoff),
        ("COMPLETED", CallState::Completed),
    ] {
        assert_eq!(call_state(name), Some(state));
    }
    assert_eq!(call_state("admitted"), None);
    assert_eq!(call_state(""), None);
}

#[test]
fn an_unknown_call_state_is_unexpected() {
    let record = sample_call().record;

    let error = stored_call(call_reply(
        &record,
        "PAUSED",
        no_outcome(),
        branch_row("ADMITTED", no_outcome(), Vec::new()),
    ))
    .unwrap_err();

    assert_unexpected(&error, "a call state", "bulk-string('\"PAUSED\"')");
}

#[test]
fn an_unknown_outcome_code_or_execution_is_unexpected() {
    let record = sample_call().record;
    let cases = [
        (
            Value::Array(vec![text("LATE"), text("NO"), Value::Int(0)]),
            "an outcome code",
            "bulk-string('\"LATE\"')",
        ),
        (
            Value::Array(vec![
                text("DEADLINE_EXCEEDED"),
                text("MAYBE"),
                Value::Int(0),
            ]),
            "an execution",
            "bulk-string('\"MAYBE\"')",
        ),
    ];

    for (outcome, expected, found) in cases {
        let error = stored_call(call_reply(
            &record,
            "COMPLETED",
            outcome,
            branch_row("COMPLETED", no_outcome(), Vec::new()),
        ))
        .unwrap_err();

        assert_unexpected(&error, expected, found);
    }
}

#[test]
fn a_stored_record_that_does_not_decode_is_unexpected() {
    let reply = Value::Array(vec![
        text("call"),
        Value::BulkString(vec![0xff]),
        Value::Int(1_000),
        Value::Int(61_000_000),
        text("ADMITTED"),
        no_outcome(),
        Value::Array(Vec::new()),
    ]);

    let error = stored_call(reply).unwrap_err();

    assert_unexpected(
        &error,
        "an encoded ostrel.internal.v1.CallRecordInit",
        "binary-data([255])",
    );
}

#[test]
fn a_session_id_that_is_empty_is_unexpected() {
    let record = sample_call().record;
    let attempt = Value::Array(vec![
        Value::Int(1),
        text("default"),
        text(REG),
        text(""),
        text(NODE),
        Value::Array(Vec::new()),
        Value::Int(2_000),
        Value::Int(32_000),
    ]);

    let error = stored_call(call_reply(
        &record,
        "RUNNING",
        no_outcome(),
        branch_row("RUNNING", no_outcome(), vec![attempt]),
    ))
    .unwrap_err();

    assert_unexpected(&error, "a session id", "bulk-string('\"\"')");
}

#[test]
fn an_attempt_number_of_zero_is_unexpected() {
    let record = sample_call().record;
    let branch = Value::Array(vec![
        text(""),
        text("ADMITTED"),
        Value::Int(0),
        Value::Int(0),
        Value::Int(0),
        no_outcome(),
        Value::Array(Vec::new()),
    ]);

    let error = stored_call(call_reply(&record, "ADMITTED", no_outcome(), branch)).unwrap_err();

    assert_unexpected(&error, "an attempt number", "int(0)");
}

#[test]
fn an_unknown_call_reply_is_unexpected() {
    let error = stored_call(Value::Array(vec![text("gone")])).unwrap_err();

    assert_unexpected(&error, "a known reply tag", "bulk-string('\"gone\"')");
}

#[test]
fn a_branch_or_attempt_that_is_not_a_row_is_unexpected() {
    let record = sample_call().record;
    let branch_not_a_row = Value::Array(vec![
        text("call"),
        Value::BulkString(record.encode_to_vec()),
        Value::Int(1_000),
        Value::Int(61_000_000),
        text("ADMITTED"),
        no_outcome(),
        Value::Array(vec![Value::Int(1)]),
    ]);
    let attempt_not_a_row = call_reply(
        &record,
        "RUNNING",
        no_outcome(),
        branch_row("RUNNING", no_outcome(), vec![Value::Int(1)]),
    );

    for reply in [branch_not_a_row, attempt_not_a_row] {
        let error = stored_call(reply).unwrap_err();

        assert_unexpected(&error, "an array", "int(1)");
    }
}
