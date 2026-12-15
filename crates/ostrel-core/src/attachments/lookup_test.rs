use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::BackendError;
use ostrel_backend::types::{
    BranchRecord, CallRecord, CallState, CancelMark, DecidedOutcome, DispatchedAttempt, SpanId,
    StoredResult, TtlError,
};
use ostrel_proto::identifiers::{AttemptNumber, Branch, CallId, OpId, Ts};
use ostrel_proto::ostrel::Dispatch;
use ostrel_proto::ostrel::gateway::v1::{
    BranchResult, Executed, Outcome, OutcomeCode, Progress, RejectReason,
};
use ostrel_proto::ostrel::internal::v1::{CallRecordInit, PolicySnapshot};

use super::*;

const NOW_MICROS: i64 = 1_800_000_000_000_000;

fn ts(micros: i64) -> Ts {
    Ts::try_from(micros).expect("the test instant is valid")
}

fn op_id() -> OpId {
    "acme.orders.v1.Orders/Create".parse().expect("an op id")
}

/// A unicast call of one branch, in `state`, with a 30 s timeout.
fn record(call_id: CallId, state: CallState) -> CallRecord {
    CallRecord {
        forwarded_token: None,
        init: CallRecordInit {
            call_id: call_id.to_string(),
            op_id: op_id().to_string(),
            policy: Some(PolicySnapshot {
                dispatch: Dispatch::Unicast.into(),
                timeout_ms: 30_000,
                ..PolicySnapshot::default()
            }),
            ..CallRecordInit::default()
        },
        dedup: None,
        admitted_at: ts(NOW_MICROS),
        deadline: ts(NOW_MICROS + 30_000_000),
        wait_until: None,
        state,
        cancel: None,
        collect: None,
        branches: vec![BranchRecord {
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
        }],
        decided_outcome: None,
        progress: None,
        outcome: None,
        expires_at: None,
        span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
    }
}

fn completed(call_id: CallId, outcome: Outcome) -> CallRecord {
    CallRecord {
        outcome: Some(outcome),
        ..record(call_id, CallState::Completed)
    }
}

fn of_code(code: OutcomeCode, executed: Executed) -> Outcome {
    Outcome {
        code: code.into(),
        executed: executed.into(),
        ..Outcome::default()
    }
}

#[test]
fn a_call_no_backend_holds_a_record_of_is_not_found() {
    let call_id = CallId::generate();

    let refused = Found::of_record(call_id, None).expect_err("there is nothing to wait on");

    assert_eq!(refused, CallRefused::NotFound { call_id });
}

#[test]
fn a_call_in_progress_reports_what_a_status_read_shows() {
    let call_id = CallId::generate();
    let progress = Progress {
        percent: Some(40),
        message: "packing".to_owned(),
        at: None,
    };
    let pending = of_code(OutcomeCode::Cancelled, Executed::Unknown);
    let running = CallRecord {
        cancel: Some(CancelMark {
            requested_at: ts(NOW_MICROS + 1),
            reason: "the caller went away".to_owned(),
            by: "orders-app".to_owned(),
        }),
        progress: Some(progress.clone()),
        branches: vec![BranchRecord {
            scheduled_retries: Vec::new(),
            pending_outcome: Some(pending.clone()),
            ..record(call_id, CallState::Running).branches.remove(0)
        }],
        ..record(call_id, CallState::Running)
    };

    let found = Found::of_record(call_id, Some(&running)).expect("the call can be waited on");

    assert_eq!(
        found,
        Found::InProgress {
            op: op_id(),
            progress: InProgress {
                state: CallState::Running,
                deadline: ts(NOW_MICROS + 30_000_000),
                timeout: Duration::from_secs(30),
                cancel_requested: true,
                progress: Some(progress),
                pending_outcome: Some(pending),
                pending_branches: Vec::new(),
                attempts: 0,
            }
        }
    );
}

#[test]
fn a_call_nobody_cancelled_reports_no_cancel_and_no_decided_outcome() {
    let call_id = CallId::generate();

    let found = Found::of_record(call_id, Some(&record(call_id, CallState::Queued)))
        .expect("the call can be waited on");

    assert_eq!(
        found,
        Found::InProgress {
            op: op_id(),
            progress: InProgress {
                state: CallState::Queued,
                deadline: ts(NOW_MICROS + 30_000_000),
                timeout: Duration::from_secs(30),
                cancel_requested: false,
                progress: None,
                pending_outcome: None,
                pending_branches: Vec::new(),
                attempts: 0,
            }
        }
    );
}

#[test]
fn a_call_in_progress_reports_the_attempts_it_has_made_as_the_last_attempt_dispatched() {
    let call_id = CallId::generate();
    let mut retried = record(call_id, CallState::Backoff);
    retried.branches[0].dispatched = [1, 2, 3]
        .map(|number| DispatchedAttempt {
            attempt: AttemptNumber::try_from(number).expect("a valid attempt number"),
            span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            queued_at: ostrel_proto::identifiers::Ts::UNIX_EPOCH,
            unclaimed_end: None,
        })
        .to_vec();
    retried.branches[0].current_attempt = AttemptNumber::try_from(4).expect("valid");

    let found = Found::of_record(call_id, Some(&retried)).expect("the call can be waited on");

    let Found::InProgress { progress, .. } = found else {
        panic!("a call in backoff is in progress");
    };
    assert_eq!(
        progress.attempts, 3,
        "a retry that is scheduled and not dispatched yet is not an attempt made"
    );
}

#[test]
fn a_terminal_call_reports_the_outcome_it_ended_with() {
    let call_id = CallId::generate();
    let outcome = of_code(OutcomeCode::Ok, Executed::Yes);

    let found = Found::of_record(call_id, Some(&completed(call_id, outcome.clone())))
        .expect("the call can be waited on");

    assert_eq!(
        found,
        Found::Completed {
            op: op_id(),
            outcome,
            cancel_requested: false,
        }
    );
}

#[test]
fn a_terminal_call_without_an_outcome_is_a_record_no_node_can_read() {
    let call_id = CallId::generate();

    let refused = Found::of_record(call_id, Some(&record(call_id, CallState::Completed)))
        .expect_err("a terminal call always has its outcome");

    assert_eq!(refused, CallRefused::NoFinalOutcome { call_id });
}

fn group(name: &str) -> Branch {
    Branch::Group(name.parse().expect("a group name"))
}

fn branch_of(name: &str, state: CallState) -> BranchRecord {
    BranchRecord {
        scheduled_retries: Vec::new(),
        branch: group(name),
        ..record(CallId::generate(), state).branches.remove(0)
    }
}

/// A Broadcast of the groups `east` and `north`, in `state`, with a 30 s timeout.
fn broadcast(call_id: CallId, state: CallState) -> CallRecord {
    let mut broadcast = record(call_id, state);
    broadcast
        .init
        .policy
        .as_mut()
        .expect("the test record has a policy snapshot")
        .dispatch = Dispatch::Broadcast.into();
    broadcast.branches = vec![branch_of("east", state), branch_of("north", state)];
    broadcast
}

fn branch_result(name: &str, code: OutcomeCode, payload: &[u8]) -> BranchResult {
    BranchResult {
        group: name.to_owned(),
        outcome: Some(of_code(code, Executed::Yes)),
        payload: payload.to_vec(),
    }
}

#[test]
fn a_broadcast_in_progress_is_found_in_progress_with_nothing_decided() {
    let call_id = CallId::generate();

    let found = Found::of_record(call_id, Some(&broadcast(call_id, CallState::Running)))
        .expect("a Broadcast is read like a unicast call");

    assert_eq!(
        found,
        Found::InProgress {
            op: op_id(),
            progress: InProgress {
                state: CallState::Running,
                deadline: ts(NOW_MICROS + 30_000_000),
                timeout: Duration::from_secs(30),
                cancel_requested: false,
                progress: None,
                pending_outcome: None,
                pending_branches: Vec::new(),
                attempts: 0,
            },
        }
    );
}

#[test]
fn a_broadcast_in_progress_reports_the_attempts_of_all_its_branches() {
    let call_id = CallId::generate();
    let mut retried = broadcast(call_id, CallState::Running);
    let dispatched = |numbers: &[u32]| -> Vec<DispatchedAttempt> {
        numbers
            .iter()
            .map(|number| DispatchedAttempt {
                attempt: AttemptNumber::try_from(*number).expect("a valid attempt number"),
                span_id: SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                queued_at: ostrel_proto::identifiers::Ts::UNIX_EPOCH,
                unclaimed_end: None,
            })
            .collect()
    };
    retried.branches[0].dispatched = dispatched(&[1, 2]);
    retried.branches[1].dispatched = dispatched(&[1]);

    let found = Found::of_record(call_id, Some(&retried)).expect("a Broadcast is read");

    let Found::InProgress { progress, .. } = found else {
        panic!("a running Broadcast is in progress");
    };
    assert_eq!(
        progress.attempts, 3,
        "an attachment that gives up reports the attempts of every branch"
    );
}

#[test]
fn a_broadcast_whose_outcome_is_decided_is_completed_and_carries_the_outcome_and_the_branches() {
    let call_id = CallId::generate();
    let mut deciding = broadcast(call_id, CallState::Running);
    let branches = vec![
        branch_result("east", OutcomeCode::Ok, b"east"),
        branch_result("north", OutcomeCode::Cancelled, b""),
    ];
    deciding.decided_outcome = Some(DecidedOutcome {
        outcome: of_code(OutcomeCode::Ok, Executed::Yes),
        branches: branches.clone(),
    });

    let found = Found::of_record(call_id, Some(&deciding)).expect("a decided Broadcast reads");

    let Found::InProgress { progress, .. } = found else {
        panic!("the call is not terminal yet: {found:?}");
    };
    assert_eq!(
        (
            progress.state,
            progress.pending_outcome,
            progress.pending_branches
        ),
        (
            CallState::Completed,
            Some(of_code(OutcomeCode::Ok, Executed::Yes)),
            branches
        ),
        "a Broadcast whose outcome is decided is finished for whoever asks, though its branches still stop"
    );
}

#[test]
fn a_unicast_call_carries_no_pending_branches() {
    let call_id = CallId::generate();
    let mut stopping = record(call_id, CallState::Running);
    stopping.branches[0].pending_outcome = Some(of_code(OutcomeCode::Cancelled, Executed::Unknown));

    let found = Found::of_record(call_id, Some(&stopping)).expect("a stopping call reads");

    let Found::InProgress { progress, .. } = found else {
        panic!("the call is not terminal yet: {found:?}");
    };
    assert_eq!(
        (progress.pending_outcome, progress.pending_branches),
        (
            Some(of_code(OutcomeCode::Cancelled, Executed::Unknown)),
            Vec::new()
        )
    );
}

#[test]
fn a_terminal_broadcast_is_completed_with_its_outcome() {
    let call_id = CallId::generate();
    let ended = CallRecord {
        outcome: Some(of_code(OutcomeCode::Incomplete, Executed::Yes)),
        ..broadcast(call_id, CallState::Completed)
    };

    let found = Found::of_record(call_id, Some(&ended)).expect("a terminal Broadcast reads");

    assert_eq!(
        found,
        Found::Completed {
            op: op_id(),
            outcome: of_code(OutcomeCode::Incomplete, Executed::Yes),
            cancel_requested: false,
        }
    );
}

#[test]
fn a_broadcast_with_no_branch_in_the_record_is_read_all_the_same() {
    let call_id = CallId::generate();
    let mut undispatched = broadcast(call_id, CallState::Queued);
    undispatched.branches.clear();

    assert!(Found::of_record(call_id, Some(&undispatched)).is_ok());
}

#[test]
fn a_call_whose_dispatch_no_node_knows_is_refused() {
    let call_id = CallId::generate();
    let mut unknown = record(call_id, CallState::Running);
    unknown
        .init
        .policy
        .as_mut()
        .expect("the test record has a policy snapshot")
        .dispatch = 47;

    let refused =
        Found::of_record(call_id, Some(&unknown)).expect_err("the dispatch does not read");

    assert_eq!(refused, CallRefused::UnknownDispatch { call_id, value: 47 });
}

#[test]
fn a_call_without_a_policy_snapshot_is_a_record_no_node_can_read() {
    let call_id = CallId::generate();
    let mut without = record(call_id, CallState::Running);
    without.init.policy = None;

    let refused = Found::of_record(call_id, Some(&without))
        .expect_err("a call's own timeout comes from its snapshot");

    assert_eq!(refused, CallRefused::NoPolicySnapshot { call_id });
}

#[test]
fn a_call_whose_snapshot_has_no_timeout_is_a_record_no_node_can_read() {
    let call_id = CallId::generate();
    let mut without = record(call_id, CallState::Running);
    without
        .init
        .policy
        .as_mut()
        .expect("the test record has a policy snapshot")
        .timeout_ms = 0;

    let refused = Found::of_record(call_id, Some(&without)).expect_err("every call has a timeout");

    assert_eq!(refused, CallRefused::ZeroTimeout { call_id });
}

#[test]
fn a_call_without_a_unicast_branch_is_a_record_no_node_can_read() {
    let call_id = CallId::generate();
    let mut without = record(call_id, CallState::Running);
    without.branches.clear();

    let refused = Found::of_record(call_id, Some(&without))
        .expect_err("a unicast call has exactly one branch");

    assert_eq!(refused, CallRefused::NoUnicastBranch { call_id });
}

#[test]
fn a_finished_call_delivers_the_outcome_and_the_response_it_kept() {
    let call_id = CallId::generate();
    let outcome = of_code(OutcomeCode::Ok, Executed::Yes);

    let finished = Finished::of_stored(
        call_id,
        &outcome,
        Some(StoredResult {
            outcome: Some(outcome.clone()),
            payload: b"the order".to_vec(),
            branches: Vec::new(),
        }),
    )
    .expect("a kept result answers the attachment");

    assert_eq!(
        finished,
        Finished {
            outcome,
            response: Bytes::from_static(b"the order"),
            branches: Vec::new(),
        }
    );
}

#[test]
fn a_finished_call_that_keeps_no_result_reports_the_outcome_it_had() {
    let call_id = CallId::generate();
    let original = Outcome {
        attempts: 1,
        ..of_code(OutcomeCode::Ok, Executed::Yes)
    };

    let refused = Finished::of_stored(call_id, &original, None)
        .expect_err("the result the attachment waited for is gone");

    assert_eq!(
        refused,
        CallRefused::ResultExpired {
            call_id,
            code: OutcomeCode::Ok,
            executed: Executed::Yes,
            attempts: 1,
        }
    );
    assert_eq!(
        refused.outcome(),
        Outcome {
            code: OutcomeCode::ResultExpired.into(),
            executed: Executed::Yes.into(),
            detail_code: "OK".to_owned(),
            attempts: 1,
            call_id: call_id.to_string(),
            ..Outcome::default()
        },
        "the original code and whether it executed survive in the outcome the caller gets"
    );
}

#[test]
fn a_stored_result_without_an_outcome_is_a_record_no_node_can_read() {
    let call_id = CallId::generate();

    let refused = Finished::of_stored(
        call_id,
        &of_code(OutcomeCode::Ok, Executed::Yes),
        Some(StoredResult {
            outcome: None,
            payload: Vec::new(),
            branches: Vec::new(),
        }),
    )
    .expect_err("a stored result always carries the outcome it is of");

    assert_eq!(refused, CallRefused::NoStoredOutcome { call_id });
}

#[test]
fn a_stored_result_of_branches_delivers_them_with_the_outcome_and_no_response() {
    let call_id = CallId::generate();
    let outcome = of_code(OutcomeCode::Incomplete, Executed::Yes);
    let branches = vec![
        branch_result("east", OutcomeCode::Ok, b"east"),
        branch_result("north", OutcomeCode::ResponderFailed, b""),
    ];

    let finished = Finished::of_stored(
        call_id,
        &outcome,
        Some(StoredResult {
            outcome: Some(outcome.clone()),
            payload: Vec::new(),
            branches: branches.clone(),
        }),
    )
    .expect("a kept result of a Broadcast answers the attachment");

    assert_eq!(
        finished,
        Finished {
            outcome,
            response: Bytes::new(),
            branches,
        }
    );
}

#[test]
fn a_call_that_is_not_found_is_rejected_without_naming_a_call() {
    let refused = CallRefused::NotFound {
        call_id: CallId::generate(),
    };

    assert_eq!(
        refused.outcome(),
        Outcome {
            code: OutcomeCode::Rejected.into(),
            executed: Executed::No.into(),
            reject_reason: RejectReason::NotFound.into(),
            detail: "unknown call".to_owned(),
            ..Outcome::default()
        },
        "a rejection names no call, as no call of the rejected request exists"
    );
}

#[test]
fn an_attachment_deadline_that_does_not_read_is_rejected_as_an_invalid_argument() {
    let call_id = CallId::generate();
    let refused = CallRefused::Deadline {
        call_id,
        error: TtlError::Zero,
    };

    assert_eq!(
        refused.outcome(),
        Outcome {
            code: OutcomeCode::Rejected.into(),
            executed: Executed::No.into(),
            reject_reason: RejectReason::InvalidArgument.into(),
            detail: "a ttl must be longer than zero".to_owned(),
            ..Outcome::default()
        }
    );
}

#[test]
fn a_record_no_node_can_read_is_an_internal_error_naming_the_call() {
    let call_id = CallId::generate();
    let refused = CallRefused::NoPolicySnapshot { call_id };

    assert_eq!(
        refused.outcome(),
        Outcome {
            code: OutcomeCode::Internal.into(),
            executed: Executed::Unknown.into(),
            detail: "internal error".to_owned(),
            call_id: call_id.to_string(),
            ..Outcome::default()
        },
        "what is wrong with the record stays on the node, which logs it with the call id"
    );
}

#[test]
fn a_backend_the_node_could_not_read_is_an_internal_error_naming_no_call() {
    let refused = CallRefused::Backend(BackendError::Invalid {
        detail: "the record does not decode".to_owned(),
    });

    assert_eq!(
        refused.outcome(),
        Outcome {
            code: OutcomeCode::Internal.into(),
            executed: Executed::Unknown.into(),
            detail: "internal error".to_owned(),
            ..Outcome::default()
        },
        "a Backend's own message never reaches the caller, and no call of this request exists"
    );
}

#[test]
fn two_refusals_of_different_kinds_are_never_equal() {
    let call_id = CallId::generate();

    assert_ne!(
        CallRefused::NotFound { call_id },
        CallRefused::NoPolicySnapshot { call_id }
    );
}

#[test]
fn a_record_that_names_no_op_id_is_one_no_node_can_read() {
    let call_id = CallId::generate();
    let nameless = CallRecord {
        init: CallRecordInit {
            op_id: "not an op id".to_owned(),
            ..record(call_id, CallState::Running).init
        },
        ..record(call_id, CallState::Running)
    };

    let refused = Found::of_record(call_id, Some(&nameless))
        .expect_err("a call whose record names no op cannot be read");

    assert_eq!(refused, CallRefused::OpNotAnOpId { call_id });
    assert_eq!(refused.outcome().code(), OutcomeCode::Internal);
    assert_eq!(refused.outcome().detail, "internal error");
}

#[test]
fn a_terminal_call_says_whether_a_cancel_of_it_was_requested() {
    let call_id = CallId::generate();
    let outcome = of_code(OutcomeCode::Cancelled, Executed::No);
    let cancelled = CallRecord {
        cancel: Some(CancelMark {
            requested_at: ts(NOW_MICROS),
            reason: "the caller went away".to_owned(),
            by: "orders-app".to_owned(),
        }),
        ..completed(call_id, outcome.clone())
    };

    let found = Found::of_record(call_id, Some(&cancelled)).expect("the call can be read");

    assert_eq!(
        found,
        Found::Completed {
            op: op_id(),
            outcome,
            cancel_requested: true,
        }
    );
}

#[test]
fn the_detail_of_a_call_no_party_may_have_is_the_one_constant_a_cancel_by_key_answers_too() {
    assert_eq!(UNKNOWN_CALL, "unknown call");
    assert_eq!(
        CallRefused::NotFound {
            call_id: CallId::generate()
        }
        .outcome()
        .detail,
        UNKNOWN_CALL
    );
}

#[test]
fn a_refusal_for_another_op_is_an_idempotency_conflict_that_executed_nothing_and_names_both_ops() {
    let call_id = CallId::generate();
    let refused = CallRefused::OtherOp {
        call_id,
        expected: Box::new("acme.orders.v1.Orders/Amend".parse().expect("an op id")),
        actual: Box::new("acme.orders.v1.Orders/Create".parse().expect("an op id")),
    };

    assert_eq!(
        refused.outcome(),
        Outcome {
            code: OutcomeCode::IdempotencyConflict.into(),
            executed: Executed::No.into(),
            detail: "the call is of acme.orders.v1.Orders/Create, not of the expected acme.orders.v1.Orders/Amend"
                .to_owned(),
            detail_code: "ATTACH_OP_MISMATCH".to_owned(),
            call_id: call_id.to_string(),
            ..Outcome::default()
        }
    );
}
