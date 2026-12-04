use std::time::Duration;

use bytes::Bytes;
use ostrel_backend::BackendError;
use ostrel_backend::types::{
    BranchRecord, CallRecord, CallState, StoredResult, TtlError, UnsupportedFeature,
};
use ostrel_proto::identifiers::{AttemptNumber, Branch, CallId, Ts};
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

/// A unicast call of one branch, in `state`, with a 30 s timeout.
fn record(call_id: CallId, state: CallState) -> CallRecord {
    CallRecord {
        init: CallRecordInit {
            call_id: call_id.to_string(),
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

    let refused = CallLookup::of_record(call_id, None).expect_err("there is nothing to wait on");

    assert_eq!(refused, AttachRefused::NotFound { call_id });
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
        cancel: Some(ostrel_backend::types::CancelMark {
            requested_at: ts(NOW_MICROS + 1),
            reason: "the caller went away".to_owned(),
            by: "orders-app".to_owned(),
        }),
        progress: Some(progress.clone()),
        branches: vec![BranchRecord {
            pending_outcome: Some(pending.clone()),
            ..record(call_id, CallState::Running).branches.remove(0)
        }],
        ..record(call_id, CallState::Running)
    };

    let found = CallLookup::of_record(call_id, Some(&running)).expect("the call can be waited on");

    assert_eq!(
        found,
        CallLookup::InProgress(InProgress {
            state: CallState::Running,
            deadline: ts(NOW_MICROS + 30_000_000),
            timeout: Duration::from_secs(30),
            cancel_requested: true,
            progress: Some(progress),
            pending_outcome: Some(pending),
        })
    );
}

#[test]
fn a_call_nobody_cancelled_reports_no_cancel_and_no_decided_outcome() {
    let call_id = CallId::generate();

    let found = CallLookup::of_record(call_id, Some(&record(call_id, CallState::Queued)))
        .expect("the call can be waited on");

    assert_eq!(
        found,
        CallLookup::InProgress(InProgress {
            state: CallState::Queued,
            deadline: ts(NOW_MICROS + 30_000_000),
            timeout: Duration::from_secs(30),
            cancel_requested: false,
            progress: None,
            pending_outcome: None,
        })
    );
}

#[test]
fn a_terminal_call_reports_the_outcome_it_ended_with() {
    let call_id = CallId::generate();
    let outcome = of_code(OutcomeCode::Ok, Executed::Yes);

    let found = CallLookup::of_record(call_id, Some(&completed(call_id, outcome.clone())))
        .expect("the call can be waited on");

    assert_eq!(found, CallLookup::Completed(outcome));
}

#[test]
fn a_terminal_call_without_an_outcome_is_a_record_no_node_can_read() {
    let call_id = CallId::generate();

    let refused = CallLookup::of_record(call_id, Some(&record(call_id, CallState::Completed)))
        .expect_err("a terminal call always has its outcome");

    assert_eq!(refused, AttachRefused::NoFinalOutcome { call_id });
}

#[test]
fn a_broadcast_call_is_refused_by_the_name_of_what_it_needs() {
    let call_id = CallId::generate();
    let mut broadcast = record(call_id, CallState::Running);
    broadcast
        .init
        .policy
        .as_mut()
        .expect("the test record has a policy snapshot")
        .dispatch = Dispatch::Broadcast.into();

    let refused = CallLookup::of_record(call_id, Some(&broadcast))
        .expect_err("the core loop waits on unicast calls only");

    assert_eq!(
        refused,
        AttachRefused::NotYetSupported {
            call_id,
            feature: UnsupportedFeature::Broadcast,
        }
    );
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
        CallLookup::of_record(call_id, Some(&unknown)).expect_err("the dispatch does not read");

    assert_eq!(
        refused,
        AttachRefused::UnknownDispatch { call_id, value: 47 }
    );
}

#[test]
fn a_call_without_a_policy_snapshot_is_a_record_no_node_can_read() {
    let call_id = CallId::generate();
    let mut without = record(call_id, CallState::Running);
    without.init.policy = None;

    let refused = CallLookup::of_record(call_id, Some(&without))
        .expect_err("a call's own timeout comes from its snapshot");

    assert_eq!(refused, AttachRefused::NoPolicySnapshot { call_id });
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

    let refused =
        CallLookup::of_record(call_id, Some(&without)).expect_err("every call has a timeout");

    assert_eq!(refused, AttachRefused::ZeroTimeout { call_id });
}

#[test]
fn a_call_without_a_unicast_branch_is_a_record_no_node_can_read() {
    let call_id = CallId::generate();
    let mut without = record(call_id, CallState::Running);
    without.branches.clear();

    let refused = CallLookup::of_record(call_id, Some(&without))
        .expect_err("a unicast call has exactly one branch");

    assert_eq!(refused, AttachRefused::NoUnicastBranch { call_id });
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
        AttachRefused::ResultExpired {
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

    assert_eq!(refused, AttachRefused::NoStoredOutcome { call_id });
}

#[test]
fn a_stored_result_of_branches_is_refused_by_the_name_of_what_it_needs() {
    let call_id = CallId::generate();
    let outcome = of_code(OutcomeCode::Incomplete, Executed::Unknown);

    let refused = Finished::of_stored(
        call_id,
        &outcome,
        Some(StoredResult {
            outcome: Some(outcome.clone()),
            payload: Vec::new(),
            branches: vec![BranchResult::default()],
        }),
    )
    .expect_err("the core loop waits on unicast calls only");

    assert_eq!(
        refused,
        AttachRefused::NotYetSupported {
            call_id,
            feature: UnsupportedFeature::Broadcast,
        }
    );
}

#[test]
fn a_call_that_is_not_found_is_rejected_without_naming_a_call() {
    let refused = AttachRefused::NotFound {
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
fn an_attachment_a_call_cannot_take_is_rejected_as_unsupported() {
    let call_id = CallId::generate();
    let refused = AttachRefused::NotYetSupported {
        call_id,
        feature: UnsupportedFeature::Broadcast,
    };

    assert_eq!(
        refused.outcome(),
        Outcome {
            code: OutcomeCode::Rejected.into(),
            executed: Executed::No.into(),
            reject_reason: RejectReason::Unsupported.into(),
            detail: "Broadcast dispatch".to_owned(),
            ..Outcome::default()
        }
    );
}

#[test]
fn an_attachment_deadline_that_does_not_read_is_rejected_as_an_invalid_argument() {
    let call_id = CallId::generate();
    let refused = AttachRefused::Deadline {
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
    let refused = AttachRefused::NoPolicySnapshot { call_id };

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
    let refused = AttachRefused::Backend(BackendError::Invalid {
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
        AttachRefused::NotFound { call_id },
        AttachRefused::NoPolicySnapshot { call_id }
    );
}
