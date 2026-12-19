use std::time::Duration;

use ostrel_core::attachments::{
    CallLookup, CallRefused, CallState, Finished, InProgress, TtlError,
};
use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    BranchResult, CallState as WireState, Executed, Outcome, OutcomeCode, Progress, RejectReason,
};
use ostrel_values::Ts;
use tonic::Code;

use crate::gateway::frames::timestamp;

use super::*;

fn deadline() -> Ts {
    Ts::try_from(1_800_000_030_000_000).expect("an instant")
}

/// The op every call of these tests is of.
fn op() -> OpId {
    "acme.orders.v1.Orders/Create".parse().expect("an op id")
}

fn in_progress() -> InProgress {
    InProgress {
        state: CallState::Running,
        deadline: deadline(),
        timeout: Duration::from_secs(30),
        cancel_requested: false,
        progress: None,
        pending_outcome: None,
        pending_branches: Vec::new(),
        attempts: 0,
    }
}

fn completed() -> Outcome {
    Outcome {
        code: OutcomeCode::Ok.into(),
        executed: Executed::Yes.into(),
        attempts: 1,
        ..Outcome::default()
    }
}

#[test]
fn a_running_call_reports_where_it_stands() {
    let call_id = CallId::generate();
    let progress = Progress {
        percent: Some(40),
        message: "halfway".to_owned(),
        at: Some(Ts::try_from(1_700_000_040_250_000_i64).unwrap().into()),
    };

    let status = call_status(
        call_id,
        Ok(CallLookup::InProgress {
            op: op(),
            progress: InProgress {
                cancel_requested: true,
                progress: Some(progress.clone()),
                ..in_progress()
            },
        }),
        true,
    )
    .expect("a running call has a status");

    assert_eq!(
        status,
        CallStatus {
            call_id: call_id.to_string(),
            op: op().to_string(),
            state: WireState::Running.into(),
            cancel_requested: true,
            deadline: Some(timestamp(deadline())),
            progress: Some(progress),
            outcome: None,
            payload: Vec::new(),
            branches: Vec::new(),
        }
    );
}

#[test]
fn a_call_whose_attempts_stop_reports_the_outcome_it_decided() {
    let cancelled = Outcome {
        code: OutcomeCode::Cancelled.into(),
        executed: Executed::Unknown.into(),
        ..Outcome::default()
    };

    let status = call_status(
        CallId::generate(),
        Ok(CallLookup::InProgress {
            op: op(),
            progress: InProgress {
                pending_outcome: Some(cancelled.clone()),
                ..in_progress()
            },
        }),
        true,
    )
    .expect("a stopping call has a status");

    assert_eq!(status.outcome, Some(cancelled));
    assert_eq!(status.state, i32::from(WireState::Running));
}

#[test]
fn every_state_a_call_passes_has_one_on_the_wire() {
    let on_the_wire = [
        (CallState::Admitted, WireState::Admitted),
        (CallState::Waiting, WireState::Waiting),
        (CallState::Queued, WireState::Queued),
        (CallState::Running, WireState::Running),
        (CallState::Backoff, WireState::Backoff),
        (CallState::Completed, WireState::Completed),
    ];

    for (state, wire) in on_the_wire {
        let status = call_status(
            CallId::generate(),
            Ok(CallLookup::InProgress {
                op: op(),
                progress: InProgress {
                    state,
                    ..in_progress()
                },
            }),
            true,
        )
        .expect("a call has a status");

        assert_eq!(status.state, i32::from(wire), "{state:?} on the wire");
    }
}

#[test]
fn a_finished_call_reports_its_outcome_and_its_result() {
    let call_id = CallId::generate();

    let status = call_status(
        call_id,
        Ok(CallLookup::Finished {
            op: op(),
            cancel_requested: true,
            finished: Finished {
                outcome: completed(),
                response: "the response".into(),
                branches: Vec::new(),
            },
        }),
        true,
    )
    .expect("a finished call has a status");

    assert_eq!(
        status,
        CallStatus {
            call_id: call_id.to_string(),
            op: op().to_string(),
            state: WireState::Completed.into(),
            cancel_requested: true,
            deadline: None,
            progress: None,
            outcome: Some(completed()),
            payload: b"the response".to_vec(),
            branches: Vec::new(),
        }
    );
}

#[test]
fn a_finished_call_keeps_its_result_to_itself_unless_the_question_asks_for_it() {
    let status = call_status(
        CallId::generate(),
        Ok(CallLookup::Finished {
            op: op(),
            cancel_requested: false,
            finished: Finished {
                outcome: completed(),
                response: "the response".into(),
                branches: Vec::new(),
            },
        }),
        false,
    )
    .expect("a finished call has a status");

    assert_eq!(status.payload, Vec::<u8>::new());
    assert_eq!(status.outcome, Some(completed()));
}

#[test]
fn a_call_whose_result_is_gone_reports_the_outcome_it_ended_with() {
    let call_id = CallId::generate();

    let status = call_status(
        call_id,
        Err(CallRefused::ResultExpired {
            call_id,
            code: OutcomeCode::Ok,
            executed: Executed::Yes,
            attempts: 2,
        }),
        true,
    )
    .expect("a call whose result expired still has a status");

    assert_eq!(
        status,
        CallStatus {
            call_id: call_id.to_string(),
            op: String::new(),
            state: WireState::Completed.into(),
            cancel_requested: false,
            deadline: None,
            progress: None,
            outcome: Some(Outcome {
                code: OutcomeCode::ResultExpired.into(),
                executed: Executed::Yes.into(),
                detail_code: "OK".to_owned(),
                attempts: 2,
                call_id: call_id.to_string(),
                ..Outcome::default()
            }),
            payload: Vec::new(),
            branches: Vec::new(),
        }
    );
}

#[test]
fn a_call_no_party_may_have_is_not_found() {
    let call_id = CallId::generate();

    let refusal = call_status(call_id, Err(CallRefused::NotFound { call_id }), true)
        .expect_err("an unknown call is refused");

    assert_eq!(refusal.code(), Code::NotFound);
    assert_eq!(refusal.message(), "unknown call");
}

#[test]
fn an_attachment_deadline_the_call_cannot_have_is_an_invalid_argument() {
    let call_id = CallId::generate();
    let error = TtlError::Zero;

    let refusal = call_status(call_id, Err(CallRefused::Deadline { call_id, error }), true)
        .expect_err("an impossible deadline is refused");

    assert_eq!(refusal.code(), Code::InvalidArgument);
    assert_eq!(refusal.message(), "a ttl must be longer than zero");
}

#[test]
fn a_record_the_node_cannot_read_is_internal() {
    let call_id = CallId::generate();

    let refusal = call_status(
        call_id,
        Err(CallRefused::NoPolicySnapshot { call_id }),
        true,
    )
    .expect_err("a record without a policy snapshot is refused");

    assert_eq!(refusal.code(), Code::Internal);
    assert_eq!(refusal.message(), "internal error");
}

#[test]
fn a_node_whose_clock_left_the_backends_range_answers_internal() {
    let call_id = CallId::generate();

    let refusal = call_status(
        call_id,
        Err(CallRefused::BackendTimeOutOfRange { call_id }),
        true,
    )
    .expect_err("a node that cannot read time is refused");

    assert_eq!(refusal.code(), Code::Internal);
    assert_eq!(refusal.message(), "internal error");
}

fn east_branch() -> BranchResult {
    BranchResult {
        group: "east".to_owned(),
        outcome: Some(completed()),
        payload: b"east".to_vec(),
    }
}

#[test]
fn a_broadcast_decided_while_its_branches_stop_reports_its_outcome_and_branches_as_completed() {
    let status = call_status(
        CallId::generate(),
        Ok(CallLookup::InProgress {
            op: op(),
            progress: InProgress {
                state: CallState::Completed,
                pending_outcome: Some(completed()),
                pending_branches: vec![east_branch()],
                attempts: 0,
                ..in_progress()
            },
        }),
        true,
    )
    .expect("a decided Broadcast has a status");

    assert_eq!(
        (status.state, status.outcome, status.branches),
        (
            i32::from(WireState::Completed),
            Some(completed()),
            vec![east_branch()]
        )
    );
}

#[test]
fn a_broadcast_decided_while_its_branches_stop_reports_no_branches_when_the_result_is_not_asked_for()
 {
    let status = call_status(
        CallId::generate(),
        Ok(CallLookup::InProgress {
            op: op(),
            progress: InProgress {
                state: CallState::Completed,
                pending_outcome: Some(completed()),
                pending_branches: vec![east_branch()],
                attempts: 0,
                ..in_progress()
            },
        }),
        false,
    )
    .expect("a decided Broadcast has a status");

    assert_eq!(
        (status.state, status.outcome, status.branches),
        (
            i32::from(WireState::Completed),
            Some(completed()),
            Vec::<BranchResult>::new()
        )
    );
}

#[test]
fn a_completed_broadcast_reports_its_branches_with_its_result() {
    let status = call_status(
        CallId::generate(),
        Ok(CallLookup::Finished {
            op: op(),
            finished: Finished {
                outcome: completed(),
                response: Vec::new().into(),
                branches: vec![east_branch()],
            },
            cancel_requested: false,
        }),
        true,
    )
    .expect("a completed Broadcast has a status");

    assert_eq!(status.branches, vec![east_branch()]);
}

#[test]
fn a_completed_broadcast_reports_no_branches_when_the_result_is_not_asked_for() {
    let status = call_status(
        CallId::generate(),
        Ok(CallLookup::Finished {
            op: op(),
            finished: Finished {
                outcome: completed(),
                response: Vec::new().into(),
                branches: vec![east_branch()],
            },
            cancel_requested: false,
        }),
        false,
    )
    .expect("a completed Broadcast has a status");

    assert_eq!(status.branches, Vec::<BranchResult>::new());
}

#[test]
fn a_refusal_that_carries_a_detail_code_keeps_it_in_the_status() {
    let outcome = Outcome {
        code: OutcomeCode::Rejected.into(),
        reject_reason: RejectReason::Unauthenticated.into(),
        detail: "the listener does not accept user tokens".to_owned(),
        detail_code: "USER_AUTH_NOT_ACCEPTED".to_owned(),
        ..Outcome::default()
    };

    let status = refusal_status(CallStatusRefused::Rejected(Box::new(outcome)));

    assert_eq!(status.code(), Code::Unauthenticated);
    assert_eq!(
        status
            .metadata()
            .get("ostrel-detail-code")
            .map(|code| code.to_str().expect("text")),
        Some("USER_AUTH_NOT_ACCEPTED")
    );
}
