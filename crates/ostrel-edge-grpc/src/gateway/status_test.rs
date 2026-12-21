use ostrel_core::admission::rejection::Rejection;
use ostrel_gateway_proto::identifiers::{CallId, IdError};
use ostrel_gateway_proto::ostrel::gateway::v1::{Outcome, OutcomeCode, RejectReason};

use super::*;

#[test]
fn every_reject_reason_has_a_status_code() {
    assert_eq!(
        code_of(RejectReason::Unauthenticated),
        Code::Unauthenticated
    );
    assert_eq!(
        code_of(RejectReason::PermissionDenied),
        Code::PermissionDenied
    );
    assert_eq!(
        code_of(RejectReason::InvalidArgument),
        Code::InvalidArgument
    );
    assert_eq!(code_of(RejectReason::NotFound), Code::NotFound);
    assert_eq!(
        code_of(RejectReason::PayloadTooLarge),
        Code::ResourceExhausted
    );
    assert_eq!(code_of(RejectReason::Unsupported), Code::Unimplemented);
    assert_eq!(
        code_of(RejectReason::PolicyInvalid),
        Code::FailedPrecondition
    );
    assert_eq!(
        code_of(RejectReason::IncompatibleContract),
        Code::FailedPrecondition
    );
    assert_eq!(
        code_of(RejectReason::SdkUnsupported),
        Code::FailedPrecondition
    );
}

#[test]
fn a_reject_reason_a_caller_never_sends_is_internal() {
    assert_eq!(code_of(RejectReason::Unspecified), Code::Internal);
}

#[test]
fn a_caller_without_a_client_token_is_unauthenticated() {
    let status = rejection_status(&Rejection::ClientTokenMissing);

    assert_eq!(status.code(), Code::Unauthenticated);
    assert_eq!(status.message(), "the client access token is missing");
}

#[test]
fn a_question_about_an_unknown_op_is_not_found() {
    let status = rejection_status(&Rejection::UnknownOp);

    assert_eq!(status.code(), Code::NotFound);
    assert_eq!(status.message(), "unknown op");
}

#[test]
fn a_user_token_a_listener_does_not_accept_is_refused_unauthenticated() {
    let status = rejection_status(&Rejection::UserAuthNotAccepted);

    assert_eq!(status.code(), Code::Unauthenticated);
    assert_eq!(status.message(), "the listener does not accept user tokens");
}

#[test]
fn a_call_stream_whose_first_frame_is_not_the_header_is_refused() {
    let status = ProtocolViolation::FirstFrameNotHeader.status();

    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(
        status.message(),
        "the first frame of a call stream must be its header"
    );
}

#[test]
fn a_call_stream_that_ends_before_its_header_is_refused() {
    let status = ProtocolViolation::NoHeader.status();

    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(
        status.message(),
        "the call stream ended before its header frame"
    );
}

#[test]
fn an_accepted_request_response_call_takes_only_cancel_and_detach() {
    let status = ProtocolViolation::FrameAfterAccepted.status();

    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(
        status.message(),
        "an accepted request-response call takes only a cancel or a detach frame"
    );
}

#[test]
fn a_frame_that_names_no_call_id_is_refused_with_what_is_wrong_with_it() {
    let status = ProtocolViolation::NotACallId(IdError::Empty).status();

    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(
        status.message(),
        "the frame names no call: identifier is empty"
    );
}

#[test]
fn a_cancel_reason_longer_than_a_call_keeps_is_refused_with_what_is_wrong_with_it() {
    let too_long = CancelReason::try_from("x".repeat(CancelReason::MAX_CHARACTERS + 1))
        .expect_err("a reason that long is refused");

    let status = ProtocolViolation::ReasonNotAReason(too_long).status();

    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(
        status.message(),
        "the cancel reason is not one a call keeps: a cancel reason has 257 characters, more than 256"
    );
}

#[test]
fn a_cancel_request_that_names_no_call_is_refused() {
    let status = ProtocolViolation::NoSelector.status();

    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(status.message(), "the cancel request names no call");
}

#[test]
fn a_key_selector_whose_op_is_not_an_op_id_is_refused_naming_why() {
    let error = "".parse::<OpId>().expect_err("empty");

    let status = ProtocolViolation::NotAnOpId(error).status();

    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(
        status.message(),
        "the op of a key selector is not an op id: OpId is empty"
    );
}

#[test]
fn the_call_a_frame_names_is_parsed_once() {
    let call_id = CallId::generate();

    assert_eq!(
        parse_call_id(&call_id.to_string()).expect("a call id"),
        call_id
    );
}

#[test]
fn a_call_a_frame_names_with_the_wrong_prefix_is_no_call_id() {
    let violation = parse_call_id("n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f")
        .expect_err("a node id is no call id");

    assert_eq!(
        violation.status().message(),
        "the frame names no call: identifier must start with `c_`"
    );
}

#[test]
fn an_expected_op_that_is_not_an_op_id_is_an_invalid_argument_that_names_the_error() {
    let status = ProtocolViolation::NotAnExpectedOpId(OpIdError::Empty).status();

    assert_eq!(status.code(), Code::InvalidArgument);
    assert_eq!(
        status.message(),
        "the op an attach expects is not an op id: OpId is empty"
    );
}

#[test]
fn a_refusal_with_a_detail_code_carries_it_in_its_metadata() {
    let status = rejection_status(&Rejection::UserAuthNotAccepted);

    assert_eq!(
        status
            .metadata()
            .get("ostrel-detail-code")
            .map(|code| code.to_str().expect("a code is text")),
        Some("USER_AUTH_NOT_ACCEPTED")
    );
    assert_eq!(status.metadata().len(), 1);
}

#[test]
fn a_refusal_with_no_detail_code_carries_no_key() {
    let status = rejection_status(&Rejection::ClientTokenMissing);

    assert!(status.metadata().get("ostrel-detail-code").is_none());
}

#[test]
fn an_outcome_that_refuses_with_a_detail_code_carries_it_as_a_rejection_does() {
    let outcome = Outcome {
        code: OutcomeCode::Rejected.into(),
        reject_reason: RejectReason::Unauthenticated.into(),
        detail: "the listener does not accept user tokens".to_owned(),
        detail_code: "USER_AUTH_NOT_ACCEPTED".to_owned(),
        ..Outcome::default()
    };

    let status = outcome_status(&outcome);

    assert_eq!(
        status
            .metadata()
            .get("ostrel-detail-code")
            .map(|code| code.to_str().expect("text")),
        Some("USER_AUTH_NOT_ACCEPTED")
    );
    assert_eq!(status.metadata().len(), 1);
    assert_eq!(status.code(), Code::Unauthenticated);
    assert_eq!(status.message(), "the listener does not accept user tokens");
}

#[test]
fn an_outcome_that_refuses_with_no_detail_code_carries_no_key() {
    let outcome = Outcome {
        code: OutcomeCode::Rejected.into(),
        reject_reason: RejectReason::NotFound.into(),
        detail: "unknown op".to_owned(),
        ..Outcome::default()
    };

    assert!(outcome_status(&outcome).metadata().is_empty());
}
