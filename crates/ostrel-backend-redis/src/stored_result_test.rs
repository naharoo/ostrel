use ostrel_backend::BackendError;
use ostrel_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};

use super::*;
use crate::error::RedisBackendError;
use crate::outcomes::encoded_details;

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

fn call_id() -> CallId {
    CALL.parse().unwrap()
}

fn text(value: &str) -> Value {
    Value::BulkString(value.as_bytes().to_vec())
}

fn bytes(value: &[u8]) -> Value {
    Value::BulkString(value.to_vec())
}

fn internal(error: &BackendError) -> &RedisBackendError {
    let BackendError::Internal { source } = error else {
        panic!("expected an internal error, got {error:?}");
    };
    source.downcast_ref::<RedisBackendError>().unwrap()
}

#[test]
fn a_call_without_a_result_reads_as_none() {
    assert_eq!(
        stored_result(&call_id(), Value::Array(vec![text("absent")])).unwrap(),
        None
    );
}

#[test]
fn a_result_is_the_calls_outcome_with_its_response_payload() {
    let reply = Value::Array(vec![
        text("result"),
        Value::Array(vec![text("OK"), text("YES"), Value::Int(1), bytes(b"")]),
        bytes(b"order 42"),
        Value::Array(Vec::new()),
    ]);

    assert_eq!(
        stored_result(&call_id(), reply).unwrap(),
        Some(StoredResult {
            outcome: Some(Outcome {
                call_id: CALL.to_owned(),
                code: OutcomeCode::Ok.into(),
                executed: Executed::Yes.into(),
                attempts: 1,
                ..Outcome::default()
            }),
            payload: b"order 42".to_vec(),
            branches: Vec::new(),
        })
    );
}

#[test]
fn a_result_without_a_response_keeps_the_details_of_its_outcome() {
    let details = Outcome {
        detail_code: "CALLER_GAVE_UP".to_owned(),
        ..Outcome::default()
    };
    let reply = Value::Array(vec![
        text("result"),
        Value::Array(vec![
            text("CANCELLED"),
            text("NO"),
            Value::Int(0),
            bytes(&encoded_details(&details)),
        ]),
        bytes(b""),
        Value::Array(Vec::new()),
    ]);

    assert_eq!(
        stored_result(&call_id(), reply).unwrap(),
        Some(StoredResult {
            outcome: Some(Outcome {
                call_id: CALL.to_owned(),
                code: OutcomeCode::Cancelled.into(),
                executed: Executed::No.into(),
                attempts: 0,
                detail_code: "CALLER_GAVE_UP".to_owned(),
                ..Outcome::default()
            }),
            payload: Vec::new(),
            branches: Vec::new(),
        })
    );
}

#[test]
fn a_result_reply_the_adapter_does_not_know_is_unexpected() {
    let cases = [
        (
            Value::Array(vec![text("nothing")]),
            "a known reply tag",
            "bulk-string('\"nothing\"')",
        ),
        (
            Value::Array(vec![text("absent"), Value::Int(1)]),
            "no more fields",
            "int(1)",
        ),
        (
            Value::Array(vec![text("result"), Value::Array(Vec::new())]),
            "a string",
            "nil",
        ),
    ];

    for (reply, expected, found) in cases {
        let error = stored_result(&call_id(), reply).unwrap_err();

        assert_eq!(
            internal(&error),
            &RedisBackendError::UnexpectedReply {
                script: "result",
                expected,
                found: found.to_owned(),
            }
        );
    }
}

#[test]
fn the_result_of_a_broadcast_lists_the_decided_result_of_each_branch() {
    let reply = Value::Array(vec![
        text("result"),
        Value::Array(vec![text("OK"), text("YES"), Value::Int(2), bytes(b"")]),
        bytes(b""),
        Value::Array(vec![
            Value::Array(vec![
                text("eu"),
                Value::Array(vec![text("OK"), text("YES"), Value::Int(1), bytes(b"")]),
                bytes(b"hello"),
            ]),
            Value::Array(vec![
                text("us"),
                Value::Array(vec![text("OK"), text("YES"), Value::Int(1), bytes(b"")]),
                bytes(b""),
            ]),
        ]),
    ]);

    let stored = stored_result(&call_id(), reply).unwrap().unwrap();

    assert_eq!(
        stored
            .branches
            .iter()
            .map(|result| (result.group.as_str(), result.payload.as_slice()))
            .collect::<Vec<_>>(),
        vec![("eu", b"hello".as_slice()), ("us", b"".as_slice())]
    );
    assert_eq!(
        stored.branches[0]
            .outcome
            .as_ref()
            .map(|outcome| outcome.call_id.as_str()),
        Some(CALL)
    );
}

#[test]
fn a_call_without_a_record_has_no_branch_results() {
    assert_eq!(
        stored_branch_results(&call_id(), Value::Array(vec![text("absent")])).unwrap(),
        None
    );
}

#[test]
fn the_branches_that_ended_are_read_in_the_order_the_script_lists_them() {
    let reply = Value::Array(vec![
        text("branches"),
        Value::Array(vec![
            Value::Array(vec![
                text("us"),
                Value::Array(vec![text("OK"), text("YES"), Value::Int(2), bytes(b"")]),
                bytes(b"again"),
            ]),
            Value::Array(vec![
                text("eu"),
                Value::Array(vec![
                    text("APP_ERROR"),
                    text("NO"),
                    Value::Int(1),
                    bytes(b""),
                ]),
                bytes(b""),
            ]),
        ]),
    ]);

    let results = stored_branch_results(&call_id(), reply).unwrap().unwrap();

    assert_eq!(
        results,
        vec![
            BranchResult {
                group: "us".to_owned(),
                outcome: Some(Outcome {
                    call_id: CALL.to_owned(),
                    code: OutcomeCode::Ok.into(),
                    executed: Executed::Yes.into(),
                    attempts: 2,
                    ..Outcome::default()
                }),
                payload: b"again".to_vec(),
            },
            BranchResult {
                group: "eu".to_owned(),
                outcome: Some(Outcome {
                    call_id: CALL.to_owned(),
                    code: OutcomeCode::AppError.into(),
                    executed: Executed::No.into(),
                    attempts: 1,
                    ..Outcome::default()
                }),
                payload: Vec::new(),
            },
        ]
    );
}

#[test]
fn a_call_with_no_branch_that_ended_reads_as_an_empty_list() {
    let reply = Value::Array(vec![text("branches"), Value::Array(Vec::new())]);

    assert_eq!(
        stored_branch_results(&call_id(), reply).unwrap(),
        Some(Vec::new())
    );
}

#[test]
fn a_branch_results_reply_the_adapter_does_not_know_is_unexpected() {
    let cases = [
        (
            Value::Array(vec![text("nothing")]),
            "a known reply tag",
            "bulk-string('\"nothing\"')",
        ),
        (
            Value::Array(vec![text("absent"), Value::Int(1)]),
            "no more fields",
            "int(1)",
        ),
        (
            Value::Array(vec![
                text("branches"),
                Value::Array(Vec::new()),
                Value::Int(1),
            ]),
            "no more fields",
            "int(1)",
        ),
        (Value::Array(vec![text("branches")]), "an array", "nil"),
    ];

    for (reply, expected, found) in cases {
        let error = stored_branch_results(&call_id(), reply).unwrap_err();

        assert_eq!(
            internal(&error),
            &RedisBackendError::UnexpectedReply {
                script: "branch_results",
                expected,
                found: found.to_owned(),
            }
        );
    }
}
