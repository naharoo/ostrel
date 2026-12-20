use ostrel_gateway_proto::ostrel::gateway::v1 as wire;
use ostrel_gateway_proto::ostrel::gateway::v1::result::Result as Answer;

use super::*;
use crate::responder::handlers::{DeclaredReply, Handled};
use crate::responder::test_support::{CALL, attempt, wire_attempt};

fn reported_by(reported: &Reported) -> wire::Result {
    reported.to_wire(&attempt(CALL, 1))
}

fn result_of(answer: Answer) -> wire::Result {
    wire::Result {
        r#ref: Some(wire_attempt(&attempt(CALL, 1))),
        result: Some(answer),
    }
}

#[test]
fn a_response_is_reported_as_the_payload_of_the_attempt() {
    let reported = Reported::of(Handled::Response(b"the response".to_vec()));

    assert_eq!(
        reported_by(&reported),
        result_of(Answer::Payload(b"the response".to_vec()))
    );
}

#[test]
fn a_declared_error_is_reported_with_its_type_and_payload_and_is_not_retryable() {
    let reply = DeclaredReply::new("acme.orders.v1.InsufficientStock", b"stock".to_vec());

    let reported = Reported::of(Handled::Declared(reply));

    assert_eq!(
        reported_by(&reported),
        result_of(Answer::AppError(wire::AppError {
            r#type: "acme.orders.v1.InsufficientStock".to_owned(),
            payload: b"stock".to_vec(),
            retryable: false,
            message: String::new(),
        }))
    );
}

#[test]
fn a_declared_error_the_handler_marked_retryable_is_reported_retryable_with_its_message() {
    let reply = DeclaredReply::new("acme.orders.v1.InsufficientStock", b"stock".to_vec())
        .retryable()
        .with_message("the warehouse is counting".to_owned());

    let reported = Reported::of(Handled::Declared(reply));

    assert_eq!(
        reported_by(&reported),
        result_of(Answer::AppError(wire::AppError {
            r#type: "acme.orders.v1.InsufficientStock".to_owned(),
            payload: b"stock".to_vec(),
            retryable: true,
            message: "the warehouse is counting".to_owned(),
        }))
    );
}

#[test]
fn a_cancellation_a_handler_returned_is_reported_as_the_cancel_acknowledgement_of_its_attempt() {
    let reported = Reported::of(Handled::Cancelled);

    assert_eq!(reported, Reported::Cancelled);
    assert_eq!(
        reported_by(&reported),
        result_of(Answer::Cancelled(wire::CancelAck {}))
    );
}

#[test]
fn an_undeclared_error_is_reported_as_a_failure_that_says_nothing_of_the_error() {
    let reported = Reported::of(Handled::Undeclared {
        description: "connection refused by db-7.internal:5432".to_owned(),
    });

    assert_eq!(reported, Reported::Failed(Failed::Undeclared));
    assert_eq!(
        reported_by(&reported),
        result_of(Answer::Failure(wire::Failure {
            detail: "the handler failed with an error the op does not declare".to_owned(),
            detail_code: "UNDECLARED_ERROR".to_owned(),
        }))
    );
}

#[test]
fn every_failure_has_the_detail_and_the_detail_code_of_its_own() {
    let reported = [
        (Failed::Panicked, "the handler panicked", ""),
        (
            Failed::Undeclared,
            "the handler failed with an error the op does not declare",
            "UNDECLARED_ERROR",
        ),
        (
            Failed::DrainTimeout,
            "the responder stopped before the handler finished",
            "DRAIN_TIMEOUT",
        ),
        (
            Failed::NoHandler,
            "the responder serves no handler for the op",
            "",
        ),
        (
            Failed::UnreadableInvocation,
            "the responder cannot read the invocation",
            "",
        ),
    ];

    for (failed, detail, detail_code) in reported {
        assert_eq!(failed.detail(), detail);
        assert_eq!(failed.detail_code(), detail_code);
        assert_eq!(
            reported_by(&Reported::Failed(failed)),
            result_of(Answer::Failure(wire::Failure {
                detail: detail.to_owned(),
                detail_code: detail_code.to_owned(),
            }))
        );
    }
}

#[test]
fn what_a_handler_failed_with_never_reaches_the_frame_that_reports_it() {
    use prost::Message as _;
    let secret = "password=hunter2";

    let reported = Reported::of(Handled::Undeclared {
        description: format!("the query failed: {secret}"),
    });

    let encoded = reported_by(&reported).encode_to_vec();
    assert!(
        !encoded
            .windows(secret.len())
            .any(|window| window == secret.as_bytes()),
        "the frame carries what the handler failed with"
    );
}
