use ostrel_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use prost_types::Timestamp;

use super::*;
use crate::outcome::{Completion, ProtocolViolation};
use crate::test_support::at;

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const OP: &str = "acme.orders.v1.Orders/Create";

fn running() -> CallStatus {
    CallStatus {
        call_id: CALL.to_owned(),
        op: OP.to_owned(),
        state: CallState::Running.into(),
        cancel_requested: false,
        deadline: Some(at(1_800_000_030).into()),
        progress: None,
        outcome: None,
        payload: Vec::new(),
        branches: Vec::new(),
    }
}

#[test]
fn a_status_read_of_a_running_call_reports_where_it_stands() -> Result<(), ProtocolViolation> {
    let snapshot = CallSnapshot::of(running())?;

    assert_eq!(snapshot.op().to_string(), OP);
    assert_eq!(snapshot.state(), CallState::Running);
    assert!(!snapshot.cancel_requested());
    assert_eq!(snapshot.deadline(), Some(at(1_800_000_030)));
    assert_eq!(snapshot.completion(), None, "a running call has not ended");
    Ok(())
}

#[test]
fn a_status_read_of_a_finished_call_reports_how_it_ended() -> Result<(), ProtocolViolation> {
    let snapshot = CallSnapshot::of(CallStatus {
        state: CallState::Completed.into(),
        outcome: Some(Outcome {
            code: OutcomeCode::Ok.into(),
            executed: Executed::Yes.into(),
            attempts: 1,
            ..Outcome::default()
        }),
        payload: b"the response".to_vec(),
        ..running()
    })?;

    assert_eq!(snapshot.state(), CallState::Completed);
    assert_eq!(
        snapshot.completion(),
        Some(&Completion::Response(b"the response".to_vec()))
    );
    Ok(())
}

#[test]
fn a_status_read_reports_a_cancel_that_was_requested() -> Result<(), ProtocolViolation> {
    let snapshot = CallSnapshot::of(CallStatus {
        cancel_requested: true,
        ..running()
    })?;

    assert!(snapshot.cancel_requested());
    Ok(())
}

#[test]
fn a_status_read_of_a_call_with_no_deadline_reports_none() -> Result<(), ProtocolViolation> {
    let snapshot = CallSnapshot::of(CallStatus {
        deadline: None,
        ..running()
    })?;

    assert_eq!(snapshot.deadline(), None);
    Ok(())
}

#[test]
fn a_status_whose_op_is_no_op_id_breaks_the_protocol() {
    assert_eq!(
        CallSnapshot::of(CallStatus {
            op: "Orders/Create".to_owned(),
            ..running()
        }),
        Err(ProtocolViolation::StatusOpNotAnOpId {
            op: "Orders/Create".to_owned()
        })
    );
}

#[test]
fn a_status_whose_deadline_is_no_point_in_time_breaks_the_protocol() {
    assert_eq!(
        CallSnapshot::of(CallStatus {
            deadline: Some(Timestamp {
                seconds: i64::MIN,
                nanos: -1
            }),
            ..running()
        }),
        Err(ProtocolViolation::StatusDeadlineNotATime)
    );
}

#[test]
fn a_status_of_a_state_this_sdk_cannot_read_breaks_the_protocol() {
    assert_eq!(
        CallSnapshot::of(CallStatus {
            state: CallState::Unspecified.into(),
            ..running()
        }),
        Err(ProtocolViolation::StatusStateUnreadable)
    );
}

#[test]
fn a_status_of_a_state_number_no_state_has_breaks_the_protocol() {
    for number in [7, 99, -1] {
        assert_eq!(
            CallSnapshot::of(CallStatus {
                state: number,
                ..running()
            }),
            Err(ProtocolViolation::StatusStateUnreadable),
            "state {number}"
        );
    }
}

#[test]
fn every_state_a_call_passes_through_is_read_back() -> Result<(), ProtocolViolation> {
    for state in [
        CallState::Admitted,
        CallState::Waiting,
        CallState::Queued,
        CallState::Running,
        CallState::Backoff,
        CallState::Completed,
    ] {
        let snapshot = CallSnapshot::of(CallStatus {
            state: state.into(),
            ..running()
        })?;

        assert_eq!(snapshot.state(), state);
    }
    Ok(())
}

#[test]
fn a_status_names_the_call_it_reports() -> Result<(), ProtocolViolation> {
    let snapshot = CallSnapshot::of(running())?;

    assert_eq!(snapshot.call_id().to_string(), CALL);
    Ok(())
}

#[test]
fn a_status_whose_call_id_is_no_call_id_breaks_the_protocol() {
    for call_id in ["", "c_not-a-call"] {
        assert_eq!(
            CallSnapshot::of(CallStatus {
                call_id: call_id.to_owned(),
                ..running()
            }),
            Err(ProtocolViolation::StatusCallNotACallId {
                call_id: call_id.to_owned()
            })
        );
    }
}
