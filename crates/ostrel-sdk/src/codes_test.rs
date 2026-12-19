use ostrel_gateway_proto::ostrel::gateway::v1 as wire;

use super::*;

const UNKNOWN_NUMBERS: [i32; 5] = [99, -1, i32::MIN, i32::MAX, 1_000];

#[test]
fn every_outcome_code_of_the_wire_reads_as_the_code_of_its_name() {
    let table = [
        (1, OutcomeCode::Ok),
        (2, OutcomeCode::AppError),
        (3, OutcomeCode::Rejected),
        (4, OutcomeCode::Throttled),
        (5, OutcomeCode::Overloaded),
        (6, OutcomeCode::NoResponders),
        (7, OutcomeCode::Unavailable),
        (8, OutcomeCode::ResponderLost),
        (9, OutcomeCode::ResponderFailed),
        (10, OutcomeCode::DeadlineExceeded),
        (11, OutcomeCode::Cancelled),
        (12, OutcomeCode::StreamInterrupted),
        (13, OutcomeCode::Incomplete),
        (14, OutcomeCode::IdempotencyConflict),
        (15, OutcomeCode::ResultExpired),
        (16, OutcomeCode::Internal),
    ];

    for (number, code) in table {
        assert_eq!(
            OutcomeCode::from_wire(number),
            Some(code),
            "number {number}"
        );
        let named = wire::OutcomeCode::try_from(number).map(|wire| wire.as_str_name());
        assert_eq!(Ok(code.as_str_name()), named, "number {number}");
    }
}

#[test]
fn an_outcome_code_the_sdk_cannot_read_is_nothing() {
    assert_eq!(OutcomeCode::from_wire(0), None);
    assert_eq!(OutcomeCode::from_wire(17), None);
    for number in UNKNOWN_NUMBERS {
        assert_eq!(OutcomeCode::from_wire(number), None, "number {number}");
    }
}

#[test]
fn every_execution_of_the_wire_reads_as_the_value_of_its_name() {
    let table = [
        (0, Executed::Unspecified),
        (1, Executed::No),
        (2, Executed::Yes),
        (3, Executed::Unknown),
    ];

    for (number, executed) in table {
        assert_eq!(Executed::from_wire(number), executed, "number {number}");
        let named = wire::Executed::try_from(number).map(|wire| wire.as_str_name());
        assert_eq!(Ok(executed.as_str_name()), named, "number {number}");
    }
}

#[test]
fn an_execution_the_sdk_cannot_read_is_unspecified() {
    assert_eq!(Executed::from_wire(4), Executed::Unspecified);
    for number in UNKNOWN_NUMBERS {
        assert_eq!(
            Executed::from_wire(number),
            Executed::Unspecified,
            "number {number}"
        );
    }
}

#[test]
fn every_reject_reason_of_the_wire_reads_as_the_reason_of_its_name() {
    let table = [
        (0, RejectReason::Unspecified),
        (1, RejectReason::Unauthenticated),
        (2, RejectReason::PermissionDenied),
        (3, RejectReason::InvalidArgument),
        (4, RejectReason::NotFound),
        (5, RejectReason::PayloadTooLarge),
        (6, RejectReason::Unsupported),
        (7, RejectReason::PolicyInvalid),
        (8, RejectReason::IncompatibleContract),
        (9, RejectReason::SdkUnsupported),
    ];

    for (number, reason) in table {
        assert_eq!(RejectReason::from_wire(number), reason, "number {number}");
        let named = wire::RejectReason::try_from(number).map(|wire| wire.as_str_name());
        assert_eq!(Ok(reason.as_str_name()), named, "number {number}");
    }
}

#[test]
fn a_reject_reason_the_sdk_cannot_read_is_unspecified() {
    assert_eq!(RejectReason::from_wire(10), RejectReason::Unspecified);
    for number in UNKNOWN_NUMBERS {
        assert_eq!(
            RejectReason::from_wire(number),
            RejectReason::Unspecified,
            "number {number}"
        );
    }
}

#[test]
fn every_call_state_of_the_wire_reads_as_the_state_of_its_name() {
    let table = [
        (1, CallState::Admitted),
        (2, CallState::Waiting),
        (3, CallState::Queued),
        (4, CallState::Running),
        (5, CallState::Backoff),
        (6, CallState::Completed),
    ];

    for (number, state) in table {
        assert_eq!(CallState::from_wire(number), Some(state), "number {number}");
        let named = wire::CallState::try_from(number).map(|wire| wire.as_str_name());
        assert_eq!(Ok(state.as_str_name()), named, "number {number}");
    }
}

#[test]
fn a_call_state_the_sdk_cannot_read_is_nothing() {
    assert_eq!(CallState::from_wire(0), None);
    assert_eq!(CallState::from_wire(7), None);
    for number in UNKNOWN_NUMBERS {
        assert_eq!(CallState::from_wire(number), None, "number {number}");
    }
}

#[test]
fn a_value_prints_the_name_the_spec_gives_it() {
    assert_eq!(
        OutcomeCode::DeadlineExceeded.to_string(),
        "DEADLINE_EXCEEDED"
    );
    assert_eq!(Executed::Unspecified.to_string(), "EXECUTED_UNSPECIFIED");
    assert_eq!(
        RejectReason::Unspecified.to_string(),
        "REJECT_REASON_UNSPECIFIED"
    );
    assert_eq!(CallState::Backoff.to_string(), "BACKOFF");
}
