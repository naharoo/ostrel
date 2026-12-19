use std::time::Duration;

use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, OutcomeCode, RejectReason};
use ostrel_values::Ts;

use super::*;
use crate::attachments::{CallState, Standing, TtlError};

fn op() -> OpId {
    "acme.orders.v1.Orders/Create".parse().expect("an op id")
}

fn deadline() -> Ts {
    Ts::try_from(1_800_000_030_000_000).expect("an instant")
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

#[test]
fn a_call_no_party_may_have_is_refused_with_the_outcome_of_an_unknown_call() {
    let call_id = CallId::generate();

    let refused = call_status(call_id, Err(CallRefused::NotFound { call_id }), true)
        .expect_err("an unknown call is refused");

    let CallStatusRefused::Rejected(outcome) = refused else {
        panic!("an unknown call is rejected, not internal");
    };
    assert_eq!(outcome.reject_reason(), RejectReason::NotFound);
    assert_eq!(outcome.detail, "unknown call");
}

#[test]
fn the_status_of_a_call_that_streams_is_refused_with_the_outcome_of_a_pattern_that_cannot_be_attached()
 {
    let call_id = CallId::generate();

    let refused = call_status(call_id, Err(CallRefused::NotAttachable { call_id }), true)
        .expect_err("a call that streams has no status");

    assert_eq!(
        refused,
        CallStatusRefused::Rejected(Box::new(CallRefused::NotAttachable { call_id }.outcome()))
    );
    assert_eq!(refused_code(&refused), "PATTERN_UNSUPPORTED");
}

#[test]
fn an_attachment_deadline_the_call_cannot_have_is_refused_as_an_invalid_argument() {
    let call_id = CallId::generate();

    let refused = call_status(
        call_id,
        Err(CallRefused::Deadline {
            call_id,
            error: TtlError::Zero,
        }),
        true,
    )
    .expect_err("an impossible deadline is refused");

    let CallStatusRefused::Rejected(outcome) = refused else {
        panic!("an impossible deadline is rejected, not internal");
    };
    assert_eq!(outcome.reject_reason(), RejectReason::InvalidArgument);
    assert_eq!(outcome.detail, "a ttl must be longer than zero");
}

#[test]
fn a_record_the_node_cannot_read_is_internal_and_names_nothing() {
    let call_id = CallId::generate();

    for refused in [
        CallRefused::NoPolicySnapshot { call_id },
        CallRefused::BackendTimeOutOfRange { call_id },
    ] {
        assert_eq!(
            call_status(call_id, Err(refused), true),
            Err(CallStatusRefused::Internal)
        );
    }
}

#[test]
fn a_call_whose_result_is_gone_still_has_a_status_with_the_code_it_ended_with() {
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

    assert_eq!(status.state, i32::from(WireState::Completed));
    let outcome = status.outcome.expect("the expired call has an outcome");
    assert_eq!(outcome.code, i32::from(OutcomeCode::ResultExpired));
    assert_eq!(outcome.detail_code, "OK");
}

#[test]
fn a_running_call_asked_without_its_result_keeps_no_branch_and_reports_its_state() {
    let call_id = CallId::generate();

    let status = call_status(
        call_id,
        Ok(CallLookup::InProgress {
            op: op(),
            progress: InProgress {
                cancel_requested: true,
                ..in_progress()
            },
        }),
        false,
    )
    .expect("a running call has a status");

    assert_eq!(status.state, i32::from(WireState::Running));
    assert!(status.cancel_requested);
    assert_eq!(status.deadline, Some(timestamp(deadline())));
    assert_eq!(status.branches, Vec::new());
}

#[test]
fn a_party_the_attach_rule_refuses_is_told_the_state_of_the_cancelled_call_alone() {
    let call_id = CallId::generate();

    let status = cancel_status(
        call_id,
        Ok(CancelAnswer::Standing(Standing {
            state: CallState::Backoff,
            cancel_requested: true,
            ended: None,
        })),
    )
    .expect("a standing is a status");

    assert_eq!(status.call_id, call_id.to_string());
    assert_eq!(status.state, i32::from(WireState::Backoff));
    assert!(status.cancel_requested);
    assert_eq!(status.op, "");
    assert_eq!(status.outcome, None);
}

fn refused_code(refused: &CallStatusRefused) -> &str {
    match refused {
        CallStatusRefused::Rejected(outcome) => &outcome.detail_code,
        CallStatusRefused::Internal => "",
    }
}
