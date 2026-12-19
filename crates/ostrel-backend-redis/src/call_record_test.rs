use std::collections::BTreeMap;

use std::num::NonZeroU32;

use ostrel_backend::types::{
    AttemptRecord, BranchRecord, CancelMark, CollectRule, DedupRef, DispatchedAttempt,
    ScheduledRetry, SessionId, StoppingMark,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode, Progress};
use ostrel_proto::ostrel::internal::v1::CallRecordInit;
use prost::Message as _;

use super::*;
use crate::error::RedisBackendError;
use crate::test_support::{sample_call, ts};

const CALL_SPAN: &str = "b7ad6b7169203331";
const ATTEMPT_SPAN: &str = "00f067aa0ba902b7";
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
        text(""),
    ])
}

fn attempt_row() -> Value {
    attempt_row_with(no_outcome(), no_outcome(), no_outcome())
}

/// An attempt row with its stopping mark, outcome and end.
fn attempt_row_with(stopping: Value, outcome: Value, ended_at: Value) -> Value {
    Value::Array(vec![
        Value::Int(1),
        text("default"),
        text(REG),
        text("s1"),
        text(NODE),
        texts(&["zone", "a", "rack", "7"]),
        Value::Int(2_000),
        Value::Int(32_000),
        stopping,
        outcome,
        ended_at,
        text("client-a"),
        text(ATTEMPT_SPAN),
        Value::Int(0),
    ])
}

fn branch_row(state: &str, outcome: Value, attempts: Vec<Value>) -> Value {
    branch_row_pending(state, outcome, attempts, no_outcome())
}

fn branch_row_pending(state: &str, outcome: Value, attempts: Vec<Value>, pending: Value) -> Value {
    Value::Array(vec![
        text(""),
        text(state),
        Value::Int(1),
        Value::Int(0),
        Value::Int(0),
        outcome,
        Value::Array(attempts),
        pending,
        no_outcome(),
        Value::Array(Vec::new()),
        Value::Array(Vec::new()),
        Value::Array(Vec::new()),
    ])
}

fn queued_branch_row(group: &str) -> Value {
    let Value::Array(mut fields) = branch_row("QUEUED", no_outcome(), Vec::new()) else {
        unreachable!("a branch row is an array")
    };
    fields.pop();
    fields.pop();
    fields.pop();
    fields.pop();
    fields.push(texts(&[group]));
    fields.push(Value::Array(Vec::new()));
    fields.push(Value::Array(Vec::new()));
    fields.push(Value::Array(Vec::new()));
    Value::Array(fields)
}

fn call_reply(record: &CallRecordInit, state: &str, outcome: Value, branch: Value) -> Value {
    call_reply_with(record, state, outcome, branch, no_outcome(), no_outcome())
}

/// A call reply with its expiry: nothing, or one time.
fn call_reply_expiring(
    record: &CallRecordInit,
    state: &str,
    outcome: Value,
    branch: Value,
    expires_at: Value,
) -> Value {
    let Value::Array(mut fields) = call_reply(record, state, outcome, branch) else {
        unreachable!("a call reply is an array");
    };
    let token = fields.pop().unwrap();
    let span = fields.pop().unwrap();
    let decided = fields.pop().unwrap();
    let collect = fields.pop().unwrap();
    let wait_until = fields.pop().unwrap();
    fields.pop();
    fields.push(expires_at);
    fields.push(wait_until);
    fields.push(collect);
    fields.push(decided);
    fields.push(span);
    fields.push(token);
    Value::Array(fields)
}

/// A call reply with its cancel mark and progress report.
fn call_reply_with(
    record: &CallRecordInit,
    state: &str,
    outcome: Value,
    branch: Value,
    cancel: Value,
    progress: Value,
) -> Value {
    Value::Array(vec![
        text("call"),
        Value::BulkString(record.encode_to_vec()),
        Value::Int(1_000),
        Value::Int(61_000_000),
        text(state),
        outcome,
        Value::Array(vec![branch]),
        cancel,
        progress,
        no_outcome(),
        no_outcome(),
        no_outcome(),
        no_outcome(),
        no_outcome(),
        text(CALL_SPAN),
        text(""),
    ])
}

fn record_of(record: &CallRecordInit, state: CallState, branch: BranchRecord) -> CallRecord {
    CallRecord {
        init: record.clone(),
        forwarded_token: None,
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
        span_id: CALL_SPAN.parse().unwrap(),
    }
}

fn unicast_branch(state: CallState) -> BranchRecord {
    BranchRecord {
        scheduled_retries: Vec::new(),
        dispatched: Vec::new(),
        queued_group: None,
        passed_over: Vec::new(),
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
fn reads_the_groups_a_queued_invocation_was_moved_out_of_in_the_order_it_left_them() {
    let record = sample_call().record;
    let Value::Array(mut fields) = queued_branch_row("gamma") else {
        unreachable!("a branch row is an array")
    };
    let scheduled = fields.pop().unwrap();
    let dispatched = fields.pop().unwrap();
    fields.pop();
    fields.push(Value::Array(vec![texts(&["beta"]), texts(&["alpha"])]));
    fields.push(dispatched);
    fields.push(scheduled);

    let stored = stored_call(call_reply(
        &record,
        "QUEUED",
        no_outcome(),
        Value::Array(fields),
    ))
    .unwrap();

    assert_eq!(
        stored,
        Some(record_of(
            &record,
            CallState::Queued,
            BranchRecord {
                scheduled_retries: Vec::new(),
                queued_group: Some("gamma".parse().expect("the group name is valid")),
                passed_over: vec![
                    "beta".parse().expect("the group name is valid"),
                    "alpha".parse().expect("the group name is valid"),
                ],
                ..unicast_branch(CallState::Queued)
            }
        ))
    );
}

#[test]
fn reads_the_group_whose_queue_holds_the_invocation_of_a_queued_branch() {
    let record = sample_call().record;

    let stored = stored_call(call_reply(
        &record,
        "QUEUED",
        no_outcome(),
        queued_branch_row("eu"),
    ))
    .unwrap();

    assert_eq!(
        stored,
        Some(record_of(
            &record,
            CallState::Queued,
            BranchRecord {
                scheduled_retries: Vec::new(),
                queued_group: Some("eu".parse().expect("the group name is valid")),
                passed_over: Vec::new(),
                ..unicast_branch(CallState::Queued)
            }
        ))
    );
}

#[test]
fn a_branch_row_whose_queued_group_is_not_a_group_name_is_unexpected() {
    let record = sample_call().record;

    let error = stored_call(call_reply(
        &record,
        "QUEUED",
        no_outcome(),
        queued_branch_row("Not A Group"),
    ))
    .unwrap_err();

    assert_unexpected(
        &error,
        "ostrel_gateway_proto::identifiers::group::GroupName",
        "bulk-string(<11 bytes>)",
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
        redelivered: false,
        client_id: "client-a".to_owned(),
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
        span_id: ATTEMPT_SPAN.parse().unwrap(),
    };
    assert_eq!(
        stored,
        Some(record_of(
            &record,
            CallState::Running,
            BranchRecord {
                scheduled_retries: Vec::new(),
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
                    scheduled_retries: Vec::new(),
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
        assert_eq!(state_name(state), name);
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

    assert_unexpected(&error, "a call state", "\"PAUSED\"");
}

#[test]
fn an_unknown_outcome_code_or_execution_is_unexpected() {
    let record = sample_call().record;
    let cases = [
        (
            Value::Array(vec![text("LATE"), text("NO"), Value::Int(0), text("")]),
            "an outcome code",
            "\"LATE\"",
        ),
        (
            Value::Array(vec![
                text("DEADLINE_EXCEEDED"),
                text("MAYBE"),
                Value::Int(0),
                text(""),
            ]),
            "an execution",
            "\"MAYBE\"",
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
        no_outcome(),
        no_outcome(),
    ]);

    let error = stored_call(reply).unwrap_err();

    assert_unexpected(
        &error,
        "an encoded ostrel.internal.v1.CallRecordInit",
        "bulk-string(<1 bytes>)",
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
        no_outcome(),
        no_outcome(),
        no_outcome(),
    ]);

    let error = stored_call(call_reply(
        &record,
        "RUNNING",
        no_outcome(),
        branch_row("RUNNING", no_outcome(), vec![attempt]),
    ))
    .unwrap_err();

    assert_unexpected(&error, "a session id", "\"\"");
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
        no_outcome(),
    ]);

    let error = stored_call(call_reply(&record, "ADMITTED", no_outcome(), branch)).unwrap_err();

    assert_unexpected(&error, "an attempt number", "int(0)");
}

#[test]
fn an_unknown_call_reply_is_unexpected() {
    let error = stored_call(Value::Array(vec![text("gone")])).unwrap_err();

    assert_unexpected(&error, "a known reply tag", "\"gone\"");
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
        no_outcome(),
        no_outcome(),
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

#[test]
fn reads_the_cancel_mark_and_progress_report_of_a_call() {
    let record = sample_call().record;
    let report = Progress {
        percent: Some(40),
        message: "40% done".to_owned(),
        at: None,
    };

    let stored = stored_call(call_reply_with(
        &record,
        "RUNNING",
        no_outcome(),
        branch_row("RUNNING", no_outcome(), Vec::new()),
        Value::Array(vec![
            Value::Int(3_000),
            text("caller gave up"),
            text("client-a"),
        ]),
        Value::Array(vec![
            Value::BulkString(report.encode_to_vec()),
            Value::Int(5_000),
        ]),
    ))
    .unwrap();

    assert_eq!(
        stored,
        Some(CallRecord {
            cancel: Some(CancelMark {
                requested_at: ts(3_000),
                reason: "caller gave up".to_owned(),
                by: "client-a".to_owned(),
            }),
            progress: Some(Progress {
                at: Some(ts(5_000).into()),
                ..report
            }),
            ..record_of(
                &record,
                CallState::Running,
                unicast_branch(CallState::Running)
            )
        })
    );
}

#[test]
fn an_empty_progress_report_is_a_report() {
    let record = sample_call().record;

    let stored = stored_call(call_reply_with(
        &record,
        "RUNNING",
        no_outcome(),
        branch_row("RUNNING", no_outcome(), Vec::new()),
        no_outcome(),
        Value::Array(vec![text("")]),
    ))
    .unwrap();

    assert_eq!(
        stored.and_then(|call| call.progress),
        Some(Progress::default())
    );
}

#[test]
fn reads_a_stopping_attempt_and_the_pending_outcome_of_its_branch_naming_the_call() {
    let record = sample_call().record;

    let stored = stored_call(call_reply(
        &record,
        "RUNNING",
        no_outcome(),
        branch_row_pending(
            "RUNNING",
            no_outcome(),
            vec![attempt_row_with(
                Value::Array(vec![text("DEADLINE"), Value::Int(9_000)]),
                no_outcome(),
                no_outcome(),
            )],
            Value::Array(vec![
                text("DEADLINE_EXCEEDED"),
                text("UNKNOWN"),
                Value::Int(1),
                text(""),
            ]),
        ),
    ))
    .unwrap()
    .unwrap();

    let branch = &stored.branches[0];
    assert_eq!(
        branch.pending_outcome,
        Some(Outcome {
            code: OutcomeCode::DeadlineExceeded.into(),
            executed: Executed::Unknown.into(),
            attempts: 1,
            call_id: record.call_id,
            ..Outcome::default()
        })
    );
    assert_eq!(
        branch.attempts[0].stopping,
        Some(StoppingMark {
            reason: "DEADLINE".to_owned(),
            since: ts(9_000),
        })
    );
}

#[test]
fn reads_an_ended_attempt_with_its_own_outcome() {
    let record = sample_call().record;

    let stored = stored_call(call_reply(
        &record,
        "COMPLETED",
        deadline_exceeded(1),
        branch_row(
            "COMPLETED",
            deadline_exceeded(1),
            vec![attempt_row_with(
                no_outcome(),
                Value::Array(vec![
                    text("RESPONDER_LOST"),
                    text("UNKNOWN"),
                    Value::Int(0),
                    text(""),
                ]),
                Value::Array(vec![Value::Int(40_000)]),
            )],
        ),
    ))
    .unwrap()
    .unwrap();

    let attempt = &stored.branches[0].attempts[0];
    assert_eq!(
        (attempt.outcome.clone(), attempt.ended_at),
        (
            Some(Outcome {
                code: OutcomeCode::ResponderLost.into(),
                executed: Executed::Unknown.into(),
                ..Outcome::default()
            }),
            Some(ts(40_000))
        )
    );
}

#[test]
fn an_unreadable_progress_report_or_stop_or_end_is_unexpected() {
    let record = sample_call().record;
    let with_progress = call_reply_with(
        &record,
        "RUNNING",
        no_outcome(),
        branch_row("RUNNING", no_outcome(), Vec::new()),
        no_outcome(),
        Value::Array(vec![Value::BulkString(vec![0xff])]),
    );
    let with_end = call_reply(
        &record,
        "RUNNING",
        no_outcome(),
        branch_row(
            "RUNNING",
            no_outcome(),
            vec![attempt_row_with(
                no_outcome(),
                no_outcome(),
                Value::Array(vec![Value::Int(1), Value::Int(2)]),
            )],
        ),
    );
    let with_cancel = call_reply_with(
        &record,
        "RUNNING",
        no_outcome(),
        branch_row("RUNNING", no_outcome(), Vec::new()),
        Value::Array(vec![Value::Int(-1), text("r"), text("by")]),
        no_outcome(),
    );
    let cases = [
        (
            with_progress,
            "an encoded ostrel.gateway.v1.Progress",
            "bulk-string(<1 bytes>)",
        ),
        (with_end, "no more fields", "int(2)"),
        (with_cancel, "a backend time", "int(-1)"),
    ];

    for (reply, expected, found) in cases {
        let error = stored_call(reply).unwrap_err();

        assert_unexpected(&error, expected, found);
    }
}

#[test]
fn reads_when_a_completed_call_expires() {
    let record = sample_call().record;

    let stored = stored_call(call_reply_expiring(
        &record,
        "COMPLETED",
        deadline_exceeded(0),
        branch_row("COMPLETED", deadline_exceeded(0), Vec::new()),
        Value::Array(vec![Value::Int(900_061_000_000)]),
    ))
    .unwrap()
    .unwrap();

    assert_eq!(stored.expires_at, Some(ts(900_061_000_000)));
}

#[test]
fn a_call_without_an_expiry_never_expires() {
    let record = sample_call().record;

    let stored = stored_call(call_reply(
        &record,
        "COMPLETED",
        deadline_exceeded(0),
        branch_row("COMPLETED", deadline_exceeded(0), Vec::new()),
    ))
    .unwrap()
    .unwrap();

    assert_eq!(stored.expires_at, None);
}

#[test]
fn an_unreadable_expiry_is_unexpected() {
    let record = sample_call().record;

    let error = stored_call(call_reply_expiring(
        &record,
        "COMPLETED",
        deadline_exceeded(0),
        branch_row("COMPLETED", deadline_exceeded(0), Vec::new()),
        Value::Array(vec![Value::Int(-1)]),
    ))
    .unwrap_err();

    assert_unexpected(&error, "a backend time", "int(-1)");
}

#[test]
fn reads_the_hashes_a_call_names_its_dedup_record_by() {
    let record = sample_call().record;
    let Value::Array(mut fields) = call_reply(
        &record,
        "ADMITTED",
        no_outcome(),
        branch_row("ADMITTED", no_outcome(), Vec::new()),
    ) else {
        unreachable!("a call reply is an array");
    };
    let token = fields.pop().unwrap();
    let span = fields.pop().unwrap();
    let decided = fields.pop().unwrap();
    let collect = fields.pop().unwrap();
    let wait_until = fields.pop().unwrap();
    let expires = fields.pop().unwrap();
    fields.pop();
    fields.push(texts(&[&"ab".repeat(32), &"cd".repeat(32)]));
    fields.push(expires);
    fields.push(wait_until);
    fields.push(collect);
    fields.push(decided);
    fields.push(span);
    fields.push(token);

    let call = stored_call(Value::Array(fields)).unwrap().unwrap();

    assert_eq!(
        call.dedup,
        Some(DedupRef {
            scope_hash: [0xab; 32],
            key_hash: [0xcd; 32],
        })
    );
}

#[test]
fn a_dedup_reference_that_is_not_two_hashes_is_unexpected() {
    let record = sample_call().record;
    for bad in [
        texts(&["ab", "cd"]),
        texts(&[&"zz".repeat(32), &"cd".repeat(32)]),
        texts(&[&"ab".repeat(32)]),
    ] {
        let Value::Array(mut fields) = call_reply(
            &record,
            "ADMITTED",
            no_outcome(),
            branch_row("ADMITTED", no_outcome(), Vec::new()),
        ) else {
            unreachable!("a call reply is an array");
        };
        let token = fields.pop().unwrap();
        let span = fields.pop().unwrap();
        let decided = fields.pop().unwrap();
        let collect = fields.pop().unwrap();
        let wait_until = fields.pop().unwrap();
        let expires = fields.pop().unwrap();
        fields.pop();
        fields.push(bad);
        fields.push(expires);
        fields.push(wait_until);
        fields.push(collect);
        fields.push(decided);
        fields.push(span);
        fields.push(token);

        assert!(stored_call(Value::Array(fields)).is_err());
    }
}

#[test]
fn reads_a_waiting_call_with_the_end_of_its_wait() {
    let record = sample_call().record;
    let Value::Array(mut fields) = call_reply(
        &record,
        "WAITING",
        no_outcome(),
        branch_row("WAITING", no_outcome(), Vec::new()),
    ) else {
        unreachable!("a call reply is an array");
    };
    let token = fields.pop().unwrap();
    let span = fields.pop().unwrap();
    let decided = fields.pop().unwrap();
    let collect = fields.pop().unwrap();
    fields.pop();
    fields.push(Value::Array(vec![Value::Int(21_000)]));
    fields.push(collect);
    fields.push(decided);
    fields.push(span);
    fields.push(token);

    let stored = stored_call(Value::Array(fields)).unwrap().unwrap();

    assert_eq!(
        (stored.state, stored.wait_until, stored.branches[0].state),
        (CallState::Waiting, Some(ts(21_000)), CallState::Waiting)
    );
}

#[test]
fn an_unreadable_end_of_the_wait_is_unexpected() {
    let record = sample_call().record;
    let Value::Array(mut fields) = call_reply(
        &record,
        "WAITING",
        no_outcome(),
        branch_row("WAITING", no_outcome(), Vec::new()),
    ) else {
        unreachable!("a call reply is an array");
    };
    fields.pop();
    fields.push(Value::Array(vec![text("soon")]));

    let error = stored_call(Value::Array(fields)).unwrap_err();

    assert!(matches!(error, BackendError::Internal { .. }));
}

fn with_collect_and_decided(reply: Value, collect: Value, decided: Value) -> Value {
    let Value::Array(mut fields) = reply else {
        unreachable!("a call reply is an array");
    };
    let token = fields.pop().unwrap();
    let span = fields.pop().unwrap();
    fields.pop();
    fields.pop();
    fields.push(collect);
    fields.push(decided);
    fields.push(span);
    fields.push(token);
    Value::Array(fields)
}

fn read(reply: Value) -> CallRecord {
    stored_call(reply).unwrap().unwrap()
}

#[test]
fn reads_the_collect_policy_of_a_broadcast() {
    let record = sample_call().record;
    let admitted = || {
        call_reply(
            &record,
            "QUEUED",
            no_outcome(),
            branch_row("QUEUED", no_outcome(), Vec::new()),
        )
    };

    let rules = [
        (
            texts(&["ALL", "0"]),
            Value::Array(vec![text("ALL"), Value::Int(0)]),
            CollectRule::All,
        ),
        (
            Value::Array(vec![text("FIRST_OK"), Value::Int(0)]),
            Value::Array(vec![text("FIRST_OK"), Value::Int(0)]),
            CollectRule::FirstOk,
        ),
        (
            Value::Array(vec![text("QUORUM"), Value::Int(2)]),
            Value::Array(vec![text("QUORUM"), Value::Int(2)]),
            CollectRule::Quorum(NonZeroU32::new(2).unwrap()),
        ),
    ];
    for (_, sent, expected) in rules {
        let call = read(with_collect_and_decided(admitted(), sent, no_outcome()));
        assert_eq!(call.collect, Some(expected));
    }
    assert_eq!(read(admitted()).collect, None);
}

#[test]
fn a_collect_policy_that_is_not_one_is_unexpected() {
    let record = sample_call().record;
    for sent in [
        Value::Array(vec![text("QUORUM"), Value::Int(0)]),
        Value::Array(vec![text("SOME"), Value::Int(0)]),
    ] {
        let reply = with_collect_and_decided(
            call_reply(
                &record,
                "QUEUED",
                no_outcome(),
                branch_row("QUEUED", no_outcome(), Vec::new()),
            ),
            sent,
            no_outcome(),
        );

        assert!(matches!(
            stored_call(reply),
            Err(BackendError::Internal { .. })
        ));
    }
}

#[test]
fn reads_the_decided_outcome_with_the_result_of_each_branch() {
    let record = sample_call().record;
    let decided = Value::Array(vec![
        deadline_exceeded(2),
        Value::Array(vec![
            Value::Array(vec![
                text("eu"),
                deadline_exceeded(1),
                Value::BulkString(b"response".to_vec()),
            ]),
            Value::Array(vec![
                text("us"),
                deadline_exceeded(1),
                Value::BulkString(Vec::new()),
            ]),
        ]),
    ]);
    let reply = with_collect_and_decided(
        call_reply(
            &record,
            "RUNNING",
            no_outcome(),
            branch_row("RUNNING", no_outcome(), Vec::new()),
        ),
        Value::Array(vec![text("ALL"), Value::Int(0)]),
        decided,
    );

    let call = read(reply);

    let decided = call.decided_outcome.unwrap();
    assert_eq!(decided.outcome.code(), OutcomeCode::DeadlineExceeded);
    assert_eq!(decided.outcome.attempts, 2);
    assert_eq!(
        decided
            .branches
            .iter()
            .map(|result| (result.group.as_str(), result.payload.as_slice()))
            .collect::<Vec<_>>(),
        vec![("eu", b"response".as_slice()), ("us", b"".as_slice())]
    );
    assert_eq!(
        decided.branches[0].outcome.as_ref().unwrap().call_id,
        record.call_id
    );
}

#[test]
fn a_span_id_that_is_not_one_is_unexpected_on_a_call_and_on_an_attempt() {
    let record = sample_call().record;
    let found = "bulk-string(<2 bytes>)";

    let Value::Array(mut fields) = call_reply(
        &record,
        "ADMITTED",
        no_outcome(),
        branch_row("ADMITTED", no_outcome(), Vec::new()),
    ) else {
        unreachable!("a call reply is an array");
    };
    fields.pop();
    fields.pop();
    fields.push(text("zz"));
    fields.push(text(""));
    assert_unexpected(
        &stored_call(Value::Array(fields)).unwrap_err(),
        "a span id",
        found,
    );

    let Value::Array(mut attempt) = attempt_row() else {
        unreachable!("an attempt row is an array");
    };
    attempt.pop();
    attempt.pop();
    attempt.push(text("zz"));
    attempt.push(Value::Int(0));
    let error = stored_call(call_reply(
        &record,
        "RUNNING",
        no_outcome(),
        branch_row("RUNNING", no_outcome(), vec![Value::Array(attempt)]),
    ))
    .unwrap_err();
    assert_unexpected(&error, "a span id", found);
}

fn redelivered_by(flag: Value) -> Result<Option<CallRecord>, BackendError> {
    let Value::Array(mut attempt) = attempt_row() else {
        unreachable!("an attempt row is an array");
    };
    attempt.pop();
    attempt.push(flag);
    stored_call(call_reply(
        &sample_call().record,
        "RUNNING",
        no_outcome(),
        branch_row("RUNNING", no_outcome(), vec![Value::Array(attempt)]),
    ))
}

#[test]
fn reads_whether_the_end_of_an_attempt_led_to_a_redelivery() {
    for (flag, expected) in [(0, false), (1, true)] {
        let record = redelivered_by(Value::Int(flag)).unwrap().unwrap();

        assert_eq!(
            record.branches[0].attempts[0].redelivered, expected,
            "{flag}"
        );
    }
}

#[test]
fn another_number_for_redelivered_is_unexpected() {
    let error = redelivered_by(Value::Int(2)).unwrap_err();

    assert_unexpected(&error, "whether the attempt led to a redelivery", "int(2)");
}

#[test]
fn a_report_stored_before_reports_were_stamped_reads_no_time() {
    let record = sample_call().record;
    let report = Progress {
        percent: Some(40),
        message: "40% done".to_owned(),
        at: Some(ts(9_000).into()),
    };

    let stored = stored_call(call_reply_with(
        &record,
        "RUNNING",
        no_outcome(),
        branch_row("RUNNING", no_outcome(), Vec::new()),
        no_outcome(),
        Value::Array(vec![Value::BulkString(report.encode_to_vec())]),
    ))
    .unwrap();

    assert_eq!(
        stored.and_then(|call| call.progress),
        Some(Progress { at: None, ..report })
    );
}

#[test]
fn a_report_that_has_a_time_but_no_text_is_a_report_with_that_time() {
    let record = sample_call().record;

    let stored = stored_call(call_reply_with(
        &record,
        "RUNNING",
        no_outcome(),
        branch_row("RUNNING", no_outcome(), Vec::new()),
        no_outcome(),
        Value::Array(vec![text(""), Value::Int(7)]),
    ))
    .unwrap();

    assert_eq!(
        stored.and_then(|call| call.progress),
        Some(Progress {
            at: Some(ts(7).into()),
            ..Progress::default()
        })
    );
}

#[test]
fn reads_the_span_id_when_queued_and_how_it_ended_unclaimed_of_each_attempt_a_dispatch_created() {
    let Value::Array(mut fields) = branch_row("QUEUED", no_outcome(), Vec::new()) else {
        unreachable!("a branch row is an array")
    };
    fields.pop();
    fields.pop();
    fields.push(Value::Array(vec![
        Value::Array(vec![
            Value::Int(1),
            text("00f067aa0ba902b7"),
            Value::Int(1_000),
            no_outcome(),
        ]),
        Value::Array(vec![
            Value::Int(2),
            text("0000000000000001"),
            Value::Int(3_000),
            Value::Array(vec![Value::Int(4_000), deadline_exceeded(0), text("eu")]),
        ]),
        Value::Array(vec![
            Value::Int(3),
            text("0000000000000002"),
            Value::Int(5_000),
            Value::Array(vec![Value::Int(6_000), deadline_exceeded(0), text("")]),
        ]),
    ]));
    fields.push(Value::Array(Vec::new()));

    let record = stored_call(call_reply(
        &sample_call().record,
        "QUEUED",
        no_outcome(),
        Value::Array(fields),
    ))
    .unwrap()
    .unwrap();

    let ts = |micros: i64| Ts::try_from(micros).unwrap();
    assert_eq!(
        record.branches[0].dispatched,
        vec![
            DispatchedAttempt {
                attempt: AttemptNumber::try_from(1).unwrap(),
                span_id: "00f067aa0ba902b7".parse().unwrap(),
                queued_at: ts(1_000),
                unclaimed_end: None,
            },
            DispatchedAttempt {
                attempt: AttemptNumber::try_from(2).unwrap(),
                span_id: "0000000000000001".parse().unwrap(),
                queued_at: ts(3_000),
                unclaimed_end: Some(UnclaimedEnd {
                    at: ts(4_000),
                    outcome: Outcome {
                        code: OutcomeCode::DeadlineExceeded.into(),
                        executed: Executed::No.into(),
                        ..Default::default()
                    },
                    group: Some("eu".parse().unwrap()),
                }),
            },
            DispatchedAttempt {
                attempt: AttemptNumber::try_from(3).unwrap(),
                span_id: "0000000000000002".parse().unwrap(),
                queued_at: ts(5_000),
                unclaimed_end: Some(UnclaimedEnd {
                    at: ts(6_000),
                    outcome: Outcome {
                        code: OutcomeCode::DeadlineExceeded.into(),
                        executed: Executed::No.into(),
                        ..Default::default()
                    },
                    group: None,
                }),
            },
        ]
    );
}

fn branch_with_scheduled(scheduled: Vec<Value>) -> Value {
    let Value::Array(mut fields) = branch_row("BACKOFF", no_outcome(), Vec::new()) else {
        unreachable!("a branch row is an array")
    };
    fields.pop();
    fields.push(Value::Array(scheduled));
    Value::Array(fields)
}

#[test]
fn reads_each_retry_a_branch_scheduled_in_order() {
    let record = stored_call(call_reply(
        &sample_call().record,
        "BACKOFF",
        no_outcome(),
        branch_with_scheduled(vec![
            Value::Array(vec![Value::Int(2), Value::Int(1_000), Value::Int(3_000)]),
            Value::Array(vec![Value::Int(3), Value::Int(8_000), Value::Int(9_500)]),
        ]),
    ))
    .unwrap()
    .unwrap();

    assert_eq!(
        record.branches[0].scheduled_retries,
        vec![
            ScheduledRetry {
                attempt: AttemptNumber::try_from(2).unwrap(),
                scheduled_at: ts(1_000),
                due_at: ts(3_000),
            },
            ScheduledRetry {
                attempt: AttemptNumber::try_from(3).unwrap(),
                scheduled_at: ts(8_000),
                due_at: ts(9_500),
            },
        ]
    );
}

#[test]
fn a_scheduled_retry_with_a_field_more_or_less_is_unexpected() {
    let more = stored_call(call_reply(
        &sample_call().record,
        "BACKOFF",
        no_outcome(),
        branch_with_scheduled(vec![Value::Array(vec![
            Value::Int(2),
            Value::Int(1_000),
            Value::Int(3_000),
            Value::Int(4),
        ])]),
    ))
    .unwrap_err();
    assert_unexpected(&more, "no more fields", "int(4)");

    let less = stored_call(call_reply(
        &sample_call().record,
        "BACKOFF",
        no_outcome(),
        branch_with_scheduled(vec![Value::Array(vec![Value::Int(2), Value::Int(1_000)])]),
    ))
    .unwrap_err();
    assert!(matches!(less, BackendError::Internal { .. }), "{less:?}");
}

#[test]
fn reads_the_forwarded_token_a_call_record_holds_and_none_for_empty_text() {
    let record = sample_call().record;
    let Value::Array(mut fields) = call_reply(
        &record,
        "RUNNING",
        no_outcome(),
        branch_row("RUNNING", no_outcome(), Vec::new()),
    ) else {
        unreachable!("a call reply is an array");
    };
    fields.pop();
    fields.push(text("eyJ.payload.signature"));

    let with_token = stored_call(Value::Array(fields)).unwrap().unwrap();
    let without = read(call_reply(
        &record,
        "RUNNING",
        no_outcome(),
        branch_row("RUNNING", no_outcome(), Vec::new()),
    ));

    assert_eq!(
        with_token.forwarded_token,
        Some(ostrel_backend::types::ForwardedToken::new(
            bytes::Bytes::from_static(b"eyJ.payload.signature")
        ))
    );
    assert_eq!(with_token.init, record, "the token is no part of init");
    assert_eq!(without.forwarded_token, None);
}
