use ostrel_core::call_revision::{CallTelling, TellingRefused};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AppError, BranchResult, CallState, CallStatus, Executed, Outcome, OutcomeCode, Progress,
    RejectReason,
};
use prost_types::Timestamp;
use serde_json::json;

use super::*;

/// A telling whose result is `{"told":<payload length>}` and whose declared error is `{"error":<type>}`.
fn telling() -> CallTelling {
    CallTelling::new(
        false,
        |payload| Ok(format!("{{\"told\":{}}}", payload.len()).into_bytes()),
        |error| Ok(format!("{{\"error\":\"{}\"}}", error.r#type).into_bytes()),
    )
}

fn refusing_telling() -> CallTelling {
    CallTelling::new(
        false,
        |_| {
            Err(TellingRefused::UnknownErrorType(
                "the result is refused".to_owned(),
            ))
        },
        |error| Err(TellingRefused::UnknownErrorType(error.r#type.clone())),
    )
}

fn outcome(code: OutcomeCode) -> Outcome {
    Outcome {
        code: code.into(),
        executed: Executed::Yes.into(),
        attempts: 2,
        call_id: "c_1".to_owned(),
        ..Outcome::default()
    }
}

fn completed(outcome: Outcome, payload: &[u8]) -> CallStatus {
    CallStatus {
        call_id: "c_1".to_owned(),
        op: "acme.orders.v1.Orders/Create".to_owned(),
        state: CallState::Completed.into(),
        outcome: Some(outcome),
        payload: payload.to_vec(),
        ..CallStatus::default()
    }
}

#[test]
fn a_call_in_progress_is_told_by_its_state_its_deadline_and_its_progress() {
    let status = CallStatus {
        call_id: "c_1".to_owned(),
        op: "acme.orders.v1.Orders/Create".to_owned(),
        state: CallState::Running.into(),
        cancel_requested: true,
        deadline: Some(Timestamp {
            seconds: 1_800_000_030,
            nanos: 0,
        }),
        progress: Some(Progress {
            percent: Some(40),
            message: "packing".to_owned(),
            at: Some(Timestamp {
                seconds: 1_800_000_010,
                nanos: 0,
            }),
        }),
        ..CallStatus::default()
    };

    let document = call_document(&status, None).expect("the status is told");

    assert_eq!(
        document,
        json!({
            "callId": "c_1",
            "op": "acme.orders.v1.Orders/Create",
            "state": "RUNNING",
            "cancelRequested": true,
            "deadline": "2027-01-15T08:00:30Z",
            "progress": {"percent": 40, "message": "packing", "at": "2027-01-15T08:00:10Z"},
        })
    );
}

#[test]
fn a_completed_call_carries_its_result_told_as_json_and_never_the_payload() {
    let status = completed(outcome(OutcomeCode::Ok), b"abc");

    let document = call_document(&status, Some(&telling())).expect("the status is told");

    assert_eq!(
        document,
        json!({
            "callId": "c_1",
            "op": "acme.orders.v1.Orders/Create",
            "state": "COMPLETED",
            "cancelRequested": false,
            "outcome": {"code": "OK", "executed": "YES", "detailCode": "", "attempts": 2, "callId": "c_1"},
            "result": {"told": 3},
        })
    );
}

#[test]
fn an_ok_call_with_an_empty_payload_still_has_its_result() {
    let status = completed(outcome(OutcomeCode::Ok), b"");

    let document = call_document(&status, Some(&telling())).expect("the status is told");

    assert_eq!(document["result"], json!({"told": 0}));
}

#[test]
fn a_call_that_did_not_end_ok_has_no_result() {
    let status = completed(outcome(OutcomeCode::ResponderLost), b"ignored");

    let document = call_document(&status, Some(&telling())).expect("the status is told");

    assert_eq!(document.get("result"), None);
    assert_eq!(document["outcome"]["code"], json!("RESPONDER_LOST"));
}

#[test]
fn a_declared_error_is_told_as_json_of_its_message_type() {
    let mut ended = outcome(OutcomeCode::AppError);
    ended.app_error = Some(AppError {
        r#type: "acme.orders.v1.OutOfStock".to_owned(),
        payload: vec![1, 2],
        retryable: true,
        message: "no stock".to_owned(),
    });

    let document =
        call_document(&completed(ended, b""), Some(&telling())).expect("the status is told");

    assert_eq!(
        document["outcome"]["appError"],
        json!({
            "type": "acme.orders.v1.OutOfStock",
            "message": "no stock",
            "retryable": true,
            "payload": {"error": "acme.orders.v1.OutOfStock"},
        })
    );
}

#[test]
fn the_branches_of_a_broadcast_are_told_each_with_its_own_outcome_and_result() {
    let mut status = completed(outcome(OutcomeCode::Incomplete), b"");
    status.branches = vec![
        BranchResult {
            group: "eu".to_owned(),
            outcome: Some(outcome(OutcomeCode::Ok)),
            payload: b"12".to_vec(),
        },
        BranchResult {
            group: "us".to_owned(),
            outcome: Some(Outcome {
                reject_reason: RejectReason::NotFound.into(),
                ..outcome(OutcomeCode::Rejected)
            }),
            payload: Vec::new(),
        },
    ];

    let document = call_document(&status, Some(&telling())).expect("the status is told");

    assert_eq!(
        document["branches"],
        json!([
            {
                "group": "eu",
                "outcome": {"code": "OK", "executed": "YES", "detailCode": "", "attempts": 2, "callId": "c_1"},
                "result": {"told": 2},
            },
            {
                "group": "us",
                "outcome": {
                    "code": "REJECTED", "executed": "YES", "detailCode": "", "attempts": 2,
                    "callId": "c_1", "rejectReason": "NOT_FOUND"
                },
            },
        ])
    );
}

#[test]
fn a_status_that_names_no_op_and_no_outcome_is_only_its_state() {
    let status = CallStatus {
        call_id: "c_1".to_owned(),
        state: CallState::Queued.into(),
        ..CallStatus::default()
    };

    assert_eq!(
        call_document(&status, None).expect("the status is told"),
        json!({"callId": "c_1", "state": "QUEUED", "cancelRequested": false})
    );
}

#[test]
fn a_result_that_cannot_be_told_refuses_the_status_and_is_never_left_out() {
    let status = completed(outcome(OutcomeCode::Ok), b"abc");

    assert_eq!(
        call_document(&status, Some(&refusing_telling())).expect_err("the result is refused"),
        DocumentRefused::Telling(TellingRefused::UnknownErrorType(
            "the result is refused".to_owned()
        ))
    );
}

#[test]
fn a_declared_error_that_cannot_be_told_refuses_the_status() {
    let mut ended = outcome(OutcomeCode::AppError);
    ended.app_error = Some(AppError {
        r#type: "acme.orders.v1.Gone".to_owned(),
        ..AppError::default()
    });

    assert_eq!(
        call_document(&completed(ended, b""), Some(&refusing_telling()))
            .expect_err("the error is refused"),
        DocumentRefused::Telling(TellingRefused::UnknownErrorType(
            "acme.orders.v1.Gone".to_owned()
        ))
    );
}

#[test]
fn a_status_that_needs_a_telling_and_has_none_is_refused_as_unread() {
    let status = completed(outcome(OutcomeCode::Ok), b"abc");

    assert_eq!(
        call_document(&status, None).expect_err("no telling"),
        DocumentRefused::NoTelling
    );
}

#[test]
fn only_a_result_a_declared_error_or_a_branch_of_either_needs_a_telling() {
    let mut declared = outcome(OutcomeCode::AppError);
    declared.app_error = Some(AppError {
        r#type: "acme.orders.v1.OutOfStock".to_owned(),
        ..AppError::default()
    });
    let branch = |code| BranchResult {
        group: "eu".to_owned(),
        outcome: Some(outcome(code)),
        payload: Vec::new(),
    };

    assert!(document_needs_telling(&completed(
        outcome(OutcomeCode::Ok),
        b""
    )));
    assert!(document_needs_telling(&completed(declared, b"")));
    assert!(document_needs_telling(&CallStatus {
        branches: vec![branch(OutcomeCode::Ok)],
        ..completed(outcome(OutcomeCode::ResponderLost), b"")
    }));
    assert!(!document_needs_telling(&CallStatus {
        op: "acme.orders.v1.Orders/Create".to_owned(),
        state: CallState::Running.into(),
        ..CallStatus::default()
    }));
    assert!(!document_needs_telling(&completed(
        outcome(OutcomeCode::ResponderLost),
        b""
    )));
    assert!(!document_needs_telling(&CallStatus {
        outcome: Some(outcome(OutcomeCode::Ok)),
        state: CallState::Running.into(),
        ..CallStatus::default()
    }));
    assert!(!document_needs_telling(&CallStatus {
        branches: vec![branch(OutcomeCode::ResponderLost)],
        ..completed(outcome(OutcomeCode::ResponderLost), b"")
    }));
}

#[test]
fn the_documents_of_a_broadcast_are_its_outcome_and_its_branches() {
    let branches = vec![BranchResult {
        group: "eu".to_owned(),
        outcome: Some(outcome(OutcomeCode::Ok)),
        payload: b"12".to_vec(),
    }];

    let document = broadcast_document(&outcome(OutcomeCode::Ok), &branches, &telling())
        .expect("the broadcast is told");

    assert_eq!(
        document,
        json!({
            "outcome": {"code": "OK", "executed": "YES", "detailCode": "", "attempts": 2, "callId": "c_1"},
            "branches": [{
                "group": "eu",
                "outcome": {"code": "OK", "executed": "YES", "detailCode": "", "attempts": 2, "callId": "c_1"},
                "result": {"told": 2},
            }],
        })
    );
}
