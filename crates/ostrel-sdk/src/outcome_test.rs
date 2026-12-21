use std::time::Duration;

use ostrel_gateway_proto::ostrel::gateway::v1::{AppError, Final, Outcome};

use super::*;

fn outcome(code: OutcomeCode) -> Outcome {
    Outcome {
        code: code.into(),
        executed: Executed::Unknown.into(),
        attempts: 1,
        ..Outcome::default()
    }
}

fn ended(outcome: Outcome, payload: &[u8]) -> Final {
    Final {
        outcome: Some(outcome),
        payload: payload.to_vec(),
        branches: Vec::new(),
    }
}

fn insufficient_stock() -> AppError {
    AppError {
        r#type: "acme.orders.v1.InsufficientStock".to_owned(),
        payload: b"the error".to_vec(),
        retryable: true,
        message: "only 2 left".to_owned(),
    }
}

/// Every outcome code that is neither a response nor an error the op declares.
const FAILURES: [OutcomeCode; 14] = [
    OutcomeCode::Rejected,
    OutcomeCode::Throttled,
    OutcomeCode::Overloaded,
    OutcomeCode::NoResponders,
    OutcomeCode::Unavailable,
    OutcomeCode::ResponderLost,
    OutcomeCode::ResponderFailed,
    OutcomeCode::DeadlineExceeded,
    OutcomeCode::Cancelled,
    OutcomeCode::StreamInterrupted,
    OutcomeCode::Incomplete,
    OutcomeCode::IdempotencyConflict,
    OutcomeCode::ResultExpired,
    OutcomeCode::Internal,
];

#[test]
fn a_final_frame_of_an_ok_call_is_its_response() {
    let completion = Completion::of_final(ended(
        Outcome {
            code: OutcomeCode::Ok.into(),
            executed: Executed::Yes.into(),
            attempts: 1,
            ..Outcome::default()
        },
        b"the response",
    ));

    assert_eq!(completion, Completion::Response(b"the response".to_vec()));
}

#[test]
fn a_final_frame_of_an_app_error_is_the_error_the_op_declares() {
    let completion = Completion::of_final(ended(
        Outcome {
            code: OutcomeCode::AppError.into(),
            executed: Executed::Yes.into(),
            app_error: Some(insufficient_stock()),
            attempts: 1,
            ..Outcome::default()
        },
        &[],
    ));

    let Completion::Declared(declared) = completion else {
        panic!("an app error is a declared error, got {completion:?}");
    };
    assert_eq!(declared.type_name(), "acme.orders.v1.InsufficientStock");
    assert_eq!(declared.payload(), b"the error");
    assert!(declared.is_retryable());
    assert_eq!(declared.message(), "only 2 left");
    assert_eq!(declared.executed(), Executed::Yes);
}

fn declared_with(executed: Executed) -> DeclaredError {
    let completion = Completion::of_final(ended(
        Outcome {
            code: OutcomeCode::AppError.into(),
            executed: executed.into(),
            app_error: Some(insufficient_stock()),
            attempts: 1,
            ..Outcome::default()
        },
        &[],
    ));
    let Completion::Declared(declared) = completion else {
        panic!("an app error is a declared error, got {completion:?}");
    };
    declared
}

#[test]
fn a_declared_error_carries_the_execution_its_outcome_said() {
    for executed in [Executed::Yes, Executed::No, Executed::Unknown] {
        assert_eq!(declared_with(executed).executed(), executed);
    }
}

#[test]
fn a_decoded_declared_error_keeps_what_the_wire_carried_and_the_execution_of_its_outcome() {
    let wire = declared_with(Executed::No);

    let error: CallError<&str> = CallError::App(wire.declared("only 2 left"));

    assert_eq!(error.executed(), Executed::No);
    let CallError::App(declared) = &error else {
        panic!("a declared error is CallError::App, got {error:?}");
    };
    assert_eq!(declared.error(), &"only 2 left");
    assert!(declared.is_retryable());
    assert_eq!(declared.message(), "only 2 left");
    assert_eq!(declared.executed(), Executed::No);
    assert_eq!(declared.clone().into_error(), "only 2 left");
}

#[test]
fn a_declared_error_built_by_hand_answers_what_it_was_given() {
    let declared = Declared::new(
        "out of stock",
        false,
        "the shelf is empty".to_owned(),
        Executed::Yes,
    );

    assert_eq!(declared.error(), &"out of stock");
    assert!(!declared.is_retryable());
    assert_eq!(declared.message(), "the shelf is empty");
    assert_eq!(declared.executed(), Executed::Yes);
}

#[test]
fn a_final_frame_of_an_app_error_that_carries_no_error_is_a_broken_protocol() {
    let completion = Completion::of_final(ended(outcome(OutcomeCode::AppError), &[]));

    let Completion::Failed(failure) = completion else {
        panic!("an app error with no error is a failure, got {completion:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::Internal);
    assert_eq!(failure.executed(), Executed::Unknown);
    assert_eq!(
        chain(&failure).join(": "),
        "the call ended INTERNAL, executed UNKNOWN: the gateway broke the call protocol: \
         its final frame reports an error the op declares and no error"
    );
}

#[test]
fn a_final_frame_without_an_outcome_is_a_broken_protocol() {
    let completion = Completion::of_final(Final::default());

    let Completion::Failed(failure) = completion else {
        panic!("a final frame with no outcome is a failure, got {completion:?}");
    };
    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(
            ProtocolViolation::FinalWithoutOutcome
        ))
    );
}

#[test]
fn a_final_frame_of_an_outcome_this_sdk_cannot_read_is_a_broken_protocol() {
    let completion = Completion::of_final(ended(
        Outcome {
            code: 0,
            ..outcome(OutcomeCode::Ok)
        },
        &[],
    ));

    let Completion::Failed(failure) = completion else {
        panic!("an unspecified outcome is a failure, got {completion:?}");
    };
    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(
            ProtocolViolation::OutcomeUnreadable
        ))
    );
}

#[test]
fn a_final_frame_of_an_outcome_number_no_code_has_is_a_broken_protocol() {
    for number in [17, 99, -1] {
        let completion = Completion::of_final(ended(
            Outcome {
                code: number,
                ..outcome(OutcomeCode::Ok)
            },
            &[],
        ));

        let Completion::Failed(failure) = completion else {
            panic!("outcome {number} is a failure, got {completion:?}");
        };
        assert_eq!(
            failure.interruption(),
            Some(&Interruption::Protocol(
                ProtocolViolation::OutcomeUnreadable
            )),
            "outcome {number}"
        );
    }
}

#[test]
fn an_execution_number_no_value_has_is_read_unspecified_on_a_failure() {
    let completion = Completion::of_final(ended(
        Outcome {
            executed: 99,
            ..outcome(OutcomeCode::Unavailable)
        },
        &[],
    ));

    let Completion::Failed(failure) = completion else {
        panic!("an unavailable call is a failure, got {completion:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(failure.executed(), Executed::Unspecified);
}

#[test]
fn an_execution_number_no_value_has_is_read_unspecified_on_a_declared_error() {
    let completion = Completion::of_final(ended(
        Outcome {
            executed: 99,
            app_error: Some(insufficient_stock()),
            ..outcome(OutcomeCode::AppError)
        },
        &[],
    ));

    let Completion::Declared(declared) = completion else {
        panic!("an app error is a declared error, got {completion:?}");
    };
    assert_eq!(declared.executed(), Executed::Unspecified);
}

#[test]
fn a_reject_reason_number_no_value_has_is_read_unspecified() {
    let completion = Completion::of_final(ended(
        Outcome {
            reject_reason: 99,
            ..outcome(OutcomeCode::Rejected)
        },
        &[],
    ));

    let Completion::Failed(failure) = completion else {
        panic!("a rejected call is a failure, got {completion:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::Rejected);
    assert_eq!(failure.reject_reason(), RejectReason::Unspecified);
}

#[test]
fn a_final_frame_of_a_failure_carries_every_field_of_its_outcome() {
    let completion = Completion::of_final(ended(
        Outcome {
            code: OutcomeCode::Rejected.into(),
            executed: Executed::No.into(),
            reject_reason: RejectReason::PermissionDenied.into(),
            detail: "the caller may not call this op".to_owned(),
            detail_code: "AUTHZ_CALL".to_owned(),
            attempts: 0,
            retry_after: None,
            call_id: "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f".to_owned(),
            ..Outcome::default()
        },
        &[],
    ));

    let Completion::Failed(failure) = completion else {
        panic!("a rejected call is a failure, got {completion:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::Rejected);
    assert_eq!(failure.executed(), Executed::No);
    assert_eq!(failure.reject_reason(), RejectReason::PermissionDenied);
    assert_eq!(failure.detail(), "the caller may not call this op");
    assert_eq!(failure.detail_code(), "AUTHZ_CALL");
    assert_eq!(failure.attempts(), 0);
    assert_eq!(failure.retry_after(), None);
    assert_eq!(failure.interruption(), None, "Ostrel decided this call");
    assert_eq!(
        chain(&failure).join(": "),
        "the call ended REJECTED, executed NO: the caller may not call this op"
    );
}

#[test]
fn a_throttled_call_reports_the_wait_the_gateway_asked_for() {
    let completion = Completion::of_final(ended(
        Outcome {
            code: OutcomeCode::Throttled.into(),
            executed: Executed::No.into(),
            retry_after: Some(prost_types::Duration {
                seconds: 2,
                nanos: 500_000_000,
            }),
            ..Outcome::default()
        },
        &[],
    ));

    let Completion::Failed(failure) = completion else {
        panic!("a throttled call is a failure, got {completion:?}");
    };
    assert_eq!(failure.retry_after(), Some(Duration::from_millis(2500)));
}

#[test]
fn a_wait_the_gateway_asked_for_that_is_no_duration_is_no_wait() {
    let completion = Completion::of_final(ended(
        Outcome {
            code: OutcomeCode::Throttled.into(),
            retry_after: Some(prost_types::Duration {
                seconds: -1,
                nanos: 0,
            }),
            ..Outcome::default()
        },
        &[],
    ));

    let Completion::Failed(failure) = completion else {
        panic!("a throttled call is a failure, got {completion:?}");
    };
    assert_eq!(failure.retry_after(), None);
}

#[test]
fn every_outcome_that_is_neither_a_response_nor_a_declared_error_is_a_failure() {
    for code in FAILURES {
        let completion = Completion::of_final(ended(outcome(code), &[]));

        let Completion::Failed(failure) = completion else {
            panic!("{code:?} is a failure");
        };
        assert_eq!(failure.code(), code);
        assert_eq!(failure.interruption(), None, "{code:?} came from Ostrel");
    }
}

#[test]
fn a_call_no_sending_of_which_reached_a_node_says_it_did_not_run() {
    let failure = Failure::interrupted(Interruption::BeforeAccepted {
        cause: StreamBroken::NeverWritten {
            message: "the node could not be reached".to_owned(),
        },
    });

    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(failure.executed(), Executed::No);
}

#[test]
fn a_stream_that_broke_before_the_call_was_accepted_never_says_the_call_did_not_run() {
    let failure = Failure::interrupted(Interruption::BeforeAccepted {
        cause: StreamBroken::Closed,
    });

    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(
        failure.executed(),
        Executed::Unknown,
        "the node may have admitted the call already"
    );
    assert_eq!(
        chain(&failure).join(": "),
        "the call ended UNAVAILABLE, executed UNKNOWN: the call's stream broke before Ostrel \
         accepted the call, which may have admitted it already: the gateway closed the call's \
         stream without a final frame"
    );
}

#[test]
fn a_deadline_that_passed_while_re_attaching_ends_the_call_deadline_exceeded() {
    let failure = Failure::interrupted(Interruption::DeadlinePassed);

    assert_eq!(failure.code(), OutcomeCode::DeadlineExceeded);
    assert_eq!(failure.executed(), Executed::Unknown);
    assert_eq!(
        chain(&failure).join(": "),
        "the call ended DEADLINE_EXCEEDED, executed UNKNOWN: the call's deadline passed while the \
         sdk was re-attaching to it"
    );
}

#[test]
fn a_caller_that_cannot_authenticate_an_attach_does_not_know_whether_the_call_ran() {
    let failure = Failure::interrupted(Interruption::AttachUnauthenticated {
        cause: TokenError::UnexpectedStatus { status: 503 },
    });

    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(failure.reject_reason(), RejectReason::Unspecified);
    assert_eq!(failure.executed(), Executed::Unknown);
}

#[test]
fn an_accepted_call_after_a_branch_of_it_says_so() {
    assert_eq!(
        ProtocolViolation::AcceptedAfterBranch.to_string(),
        "the gateway accepted the call after it sent a branch of it"
    );
}

#[test]
fn a_caller_that_cannot_authenticate_an_attach_prints_the_token_error_as_the_last_level_of_its_chain()
 {
    let failure = Failure::interrupted(Interruption::AttachUnauthenticated {
        cause: TokenError::UnexpectedStatus { status: 503 },
    });

    assert_eq!(
        chain(&failure),
        vec![
            "the call ended UNAVAILABLE, executed UNKNOWN".to_owned(),
            "the sdk could not attach to the accepted call: the caller has no access token"
                .to_owned(),
            "the token endpoint answered 503, which is no token response".to_owned(),
        ]
    );
}

#[test]
fn a_caller_that_cannot_authenticate_never_ran_its_call() {
    let failure = Failure::interrupted(Interruption::Unauthenticated {
        cause: TokenError::UnexpectedStatus { status: 503 },
    });

    assert_eq!(failure.code(), OutcomeCode::Rejected);
    assert_eq!(failure.reject_reason(), RejectReason::Unauthenticated);
    assert_eq!(
        failure.executed(),
        Executed::No,
        "a call with no token is never sent"
    );
    assert_eq!(
        chain(&failure).join(": "),
        "the call ended REJECTED, executed NO: the caller has no access token: the token endpoint \
         answered 503, which is no token response"
    );
}

#[test]
fn a_failure_the_sdk_stood_in_for_names_what_interrupted_the_call() {
    let failure =
        Failure::interrupted(Interruption::Protocol(ProtocolViolation::UnexpectedFrame {
            frame: ServerFrameKind::Item,
        }));

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(
            ProtocolViolation::UnexpectedFrame {
                frame: ServerFrameKind::Item
            }
        ))
    );
    assert_eq!(
        chain(&failure).join(": "),
        "the call ended INTERNAL, executed UNKNOWN: the gateway broke the call protocol: the \
         call's stream carried an item, which a call of its kind is never sent"
    );
}

#[test]
fn a_stream_that_went_silent_names_how_long_it_carried_nothing() {
    let failure = Failure::interrupted(Interruption::BeforeAccepted {
        cause: StreamBroken::Silent {
            without_a_frame: Duration::from_mins(1) + Duration::from_secs(30),
        },
    });

    assert_eq!(
        failure.detail(),
        "the call's stream broke before Ostrel accepted the call, which may have admitted it \
         already: the call's stream carried no frame for 90s, so the gateway serving it is gone"
    );
}

#[test]
fn a_node_that_moved_the_call_elsewhere_names_its_reason() {
    let broken = StreamBroken::Moved {
        reason: "DRAINING".to_owned(),
    };

    assert_eq!(
        broken.to_string(),
        "the node serving the call moved it elsewhere: DRAINING"
    );
}

#[test]
fn a_stream_the_gateway_ended_with_a_status_names_it() {
    let broken = StreamBroken::Rpc {
        code: RpcCode::Unavailable,
        message: "the node is draining".to_owned(),
    };

    assert_eq!(
        broken.to_string(),
        "the gateway ended the call's stream Unavailable: the node is draining"
    );
}

#[test]
fn every_protocol_violation_of_a_call_stream_names_what_was_wrong() {
    for (violation, message) in [
        (
            ProtocolViolation::EmptyFrame,
            "a server frame of the call's stream carries no frame",
        ),
        (
            ProtocolViolation::UnexpectedFrame {
                frame: ServerFrameKind::Credits,
            },
            "the call's stream carried credits, which a call of its kind is never sent",
        ),
        (
            ProtocolViolation::BeforeAccepted {
                frame: ServerFrameKind::Progress,
            },
            "the call's stream carried progress before Ostrel accepted the call",
        ),
        (
            ProtocolViolation::ProgressOutOfRange { percent: 101 },
            "the call reports progress of 101 percent, which is more than a hundred",
        ),
        (
            ProtocolViolation::PayloadOnAStreamEnd,
            "the final frame of a call that answers in items carries a payload",
        ),
        (
            ProtocolViolation::AcceptedTwice,
            "the gateway accepted the call twice",
        ),
        (
            ProtocolViolation::AcceptedNotACallId {
                call_id: "not-a-call".to_owned(),
            },
            "the call `not-a-call` the gateway accepted is no call id",
        ),
        (
            ProtocolViolation::AcceptedWithoutDeadline,
            "the call the gateway accepted carries no deadline",
        ),
        (
            ProtocolViolation::AcceptedDeadlineNotATime,
            "the deadline of the call the gateway accepted is no point in time",
        ),
        (
            ProtocolViolation::FinalWithoutOutcome,
            "its final frame carries no outcome",
        ),
        (
            ProtocolViolation::AppErrorWithoutError,
            "its final frame reports an error the op declares and no error",
        ),
        (
            ProtocolViolation::OutcomeUnreadable,
            "its final frame reports an outcome this sdk cannot read",
        ),
    ] {
        assert_eq!(violation.to_string(), message);
    }
}

#[test]
fn every_kind_of_server_frame_reads_back_its_name() {
    for (kind, name) in [
        (ServerFrameKind::Accepted, "an accepted call"),
        (ServerFrameKind::Item, "an item"),
        (ServerFrameKind::Credits, "credits"),
        (ServerFrameKind::Progress, "progress"),
        (ServerFrameKind::Branch, "a branch result"),
        (ServerFrameKind::Final, "a final frame"),
        (ServerFrameKind::Moved, "a moved call"),
        (ServerFrameKind::Keepalive, "a keepalive"),
    ] {
        assert_eq!(kind.to_string(), name);
    }
}

#[test]
fn an_error_the_op_declares_reports_the_execution_its_outcome_said_and_is_never_a_constant() {
    for executed in [Executed::Yes, Executed::No, Executed::Unknown] {
        let declared: CallError<&str> =
            CallError::App(Declared::new("only 2 left", false, String::new(), executed));

        assert_eq!(declared.executed(), executed);
    }
    let declared: CallError<&str> = CallError::App(Declared::new(
        "only 2 left",
        false,
        String::new(),
        Executed::Yes,
    ));
    assert_eq!(
        declared.to_string(),
        "the op reported an error it declares: only 2 left"
    );
}

#[test]
fn a_call_error_that_carries_a_failure_reports_the_execution_of_that_failure() {
    let refused: CallError<&str> = CallError::Ostrel(Failure::interrupted(Interruption::Protocol(
        ProtocolViolation::EmptyFrame,
    )));

    assert_eq!(refused.executed(), Executed::Unknown);
    assert_eq!(
        chain(&refused).join(": "),
        "the call ended INTERNAL, executed UNKNOWN: the gateway broke the call protocol: a server \
         frame of the call's stream carries no frame"
    );
}

#[test]
fn a_failure_whose_outcome_said_nothing_more_reports_only_its_code_and_its_execution() {
    let completion = Completion::of_final(ended(
        Outcome {
            code: OutcomeCode::Overloaded.into(),
            executed: Executed::No.into(),
            ..Outcome::default()
        },
        &[],
    ));

    let Completion::Failed(failure) = completion else {
        panic!("an overloaded call is a failure, got {completion:?}");
    };
    assert_eq!(
        chain(&failure).join(": "),
        "the call ended OVERLOADED, executed NO"
    );
}

#[test]
fn a_failure_the_sdk_stood_in_for_carries_the_interruption_as_its_source() {
    let failure = Failure::interrupted(Interruption::DeadlinePassed);

    let source = std::error::Error::source(&failure).expect("the interruption is its source");
    assert_eq!(
        source.to_string(),
        "the call's deadline passed while the sdk was re-attaching to it"
    );
}

#[test]
fn a_failure_ostrel_decided_has_no_source() {
    let completion = Completion::of_final(ended(outcome(OutcomeCode::Cancelled), &[]));

    let Completion::Failed(failure) = completion else {
        panic!("a cancelled call is a failure, got {completion:?}");
    };
    assert!(std::error::Error::source(&failure).is_none());
}

#[test]
fn a_request_the_sdk_refused_to_send_never_ran_its_call() {
    let failure = Failure::interrupted(Interruption::InvalidRequest {
        detail: "the idempotency key field `order_id` of `acme.orders.v1.Orders/Create` is empty"
            .to_owned(),
    });

    assert_eq!(failure.code(), OutcomeCode::Rejected);
    assert_eq!(failure.reject_reason(), RejectReason::InvalidArgument);
    assert_eq!(
        failure.executed(),
        Executed::No,
        "a request the sdk refused is never sent"
    );
    assert_eq!(failure.detail_code(), "");
    assert_eq!(
        chain(&failure).join(": "),
        "the call ended REJECTED, executed NO: the sdk refused the request before sending it: the \
         idempotency key field `order_id` of `acme.orders.v1.Orders/Create` is empty"
    );
}

#[test]
fn a_result_the_sdk_cannot_read_was_produced_by_a_handler_that_ran() {
    let failure = Failure::interrupted(Interruption::UnreadableResponse {
        reason: "the response does not decode".to_owned(),
        executed: Executed::Yes,
    });

    assert_eq!(failure.code(), OutcomeCode::Internal);
    assert_eq!(failure.reject_reason(), RejectReason::Unspecified);
    assert_eq!(failure.detail_code(), "INVALID_RESPONSE");
    assert_eq!(
        failure.executed(),
        Executed::Yes,
        "the handler returned the result the sdk cannot read"
    );
    assert_eq!(
        chain(&failure).join(": "),
        "the call ended INTERNAL, executed YES: the result the responder sent cannot be read: the \
         response does not decode"
    );
}

#[test]
fn an_error_the_op_does_not_declare_was_reported_by_a_handler_that_ran() {
    let failure = Failure::interrupted(Interruption::UndeclaredError {
        type_name: "acme.orders.v1.Teapot".to_owned(),
        executed: Executed::Yes,
    });

    assert_eq!(failure.code(), OutcomeCode::ResponderFailed);
    assert_eq!(failure.reject_reason(), RejectReason::Unspecified);
    assert_eq!(failure.detail_code(), "UNDECLARED_ERROR");
    assert_eq!(failure.executed(), Executed::Yes);
    assert_eq!(
        chain(&failure).join(": "),
        "the call ended RESPONDER_FAILED, executed YES: the responder reported \
         `acme.orders.v1.Teapot`, which the op does not declare"
    );
}

#[test]
fn a_failure_of_each_new_interruption_names_it_and_chains_it_as_its_source() {
    for interruption in [
        Interruption::InvalidRequest {
            detail: "the key is empty".to_owned(),
        },
        Interruption::UnreadableResponse {
            reason: "the response does not decode".to_owned(),
            executed: Executed::Yes,
        },
        Interruption::UndeclaredError {
            type_name: "acme.orders.v1.Teapot".to_owned(),
            executed: Executed::Yes,
        },
    ] {
        let message = interruption.to_string();
        let failure = Failure::interrupted(interruption);

        assert_eq!(
            std::error::Error::source(&failure)
                .expect("the interruption is its source")
                .to_string(),
            message
        );
        assert_eq!(failure.detail(), message);
        assert_eq!(failure.attempts(), 0);
        assert_eq!(failure.retry_after(), None);
    }
}

#[test]
fn a_call_error_reports_the_execution_of_every_interruption_that_stood_in_for_a_result() {
    for (interruption, executed) in [
        (
            Interruption::InvalidRequest {
                detail: "the key is empty".to_owned(),
            },
            Executed::No,
        ),
        (
            Interruption::UnreadableResponse {
                reason: "the response does not decode".to_owned(),
                executed: Executed::Yes,
            },
            Executed::Yes,
        ),
        (
            Interruption::UndeclaredError {
                type_name: "acme.orders.v1.Teapot".to_owned(),
                executed: Executed::Yes,
            },
            Executed::Yes,
        ),
    ] {
        let error: CallError<&str> = CallError::Ostrel(Failure::interrupted(interruption));

        assert_eq!(error.executed(), executed);
    }
}

/// What a program that prints an error and each of its causes down the chain prints, one line each.
fn chain(error: &(dyn std::error::Error + 'static)) -> Vec<String> {
    std::iter::successors(Some(error), |level| level.source())
        .map(ToString::to_string)
        .collect()
}

#[test]
fn a_failure_that_stood_in_for_a_final_frame_prints_each_level_of_its_chain_once() {
    let failure = Failure::interrupted(Interruption::BeforeAccepted {
        cause: StreamBroken::Closed,
    });

    assert_eq!(
        chain(&failure),
        vec![
            "the call ended UNAVAILABLE, executed UNKNOWN".to_owned(),
            "the call's stream broke before Ostrel accepted the call, which may have admitted it \
             already"
                .to_owned(),
            "the gateway closed the call's stream without a final frame".to_owned(),
        ]
    );
}

#[test]
fn a_failure_of_a_caller_with_no_token_keeps_the_token_error_in_its_chain() {
    let failure = Failure::interrupted(Interruption::Unauthenticated {
        cause: TokenError::UnexpectedStatus { status: 503 },
    });

    assert_eq!(
        chain(&failure),
        vec![
            "the call ended REJECTED, executed NO".to_owned(),
            "the caller has no access token".to_owned(),
            "the token endpoint answered 503, which is no token response".to_owned(),
        ]
    );
}

#[test]
fn a_failure_of_a_broken_protocol_keeps_the_violation_in_its_chain() {
    let failure = Failure::interrupted(Interruption::Protocol(ProtocolViolation::AcceptedTwice));

    assert_eq!(
        chain(&failure),
        vec![
            "the call ended INTERNAL, executed UNKNOWN".to_owned(),
            "the gateway broke the call protocol".to_owned(),
            "the gateway accepted the call twice".to_owned(),
        ]
    );
}

#[test]
fn a_failure_of_a_re_attach_keeps_the_break_in_its_chain() {
    let failure = Failure::interrupted(Interruption::Reattach {
        cause: StreamBroken::Moved {
            reason: "DRAINING".to_owned(),
        },
    });

    assert_eq!(
        chain(&failure),
        vec![
            "the call ended UNAVAILABLE, executed UNKNOWN".to_owned(),
            "the sdk could not re-attach to the accepted call".to_owned(),
            "the node serving the call moved it elsewhere: DRAINING".to_owned(),
        ]
    );
}

#[test]
fn a_failure_the_sdk_stood_in_for_without_a_cause_prints_its_own_level_and_the_interruption() {
    let failure = Failure::interrupted(Interruption::DeadlinePassed);

    assert_eq!(
        chain(&failure),
        vec![
            "the call ended DEADLINE_EXCEEDED, executed UNKNOWN".to_owned(),
            "the call's deadline passed while the sdk was re-attaching to it".to_owned(),
        ]
    );
}

#[test]
fn a_failure_the_gateway_decided_prints_its_detail_on_its_own_level() {
    let completion = Completion::of_final(ended(
        Outcome {
            detail: "no responder serves the op".to_owned(),
            ..outcome(OutcomeCode::NoResponders)
        },
        &[],
    ));
    let Completion::Failed(failure) = completion else {
        panic!("a decided failure is a failure, got {completion:?}");
    };

    assert_eq!(
        chain(&failure),
        vec![
            "the call ended NO_RESPONDERS, executed UNKNOWN: no responder serves the op".to_owned()
        ]
    );
}

#[test]
fn a_call_error_of_an_outcome_prints_the_failure_chain_once() {
    let error: CallError<&str> = CallError::Ostrel(Failure::interrupted(Interruption::Protocol(
        ProtocolViolation::AcceptedTwice,
    )));

    assert_eq!(
        chain(&error),
        vec![
            "the call ended INTERNAL, executed UNKNOWN".to_owned(),
            "the gateway broke the call protocol".to_owned(),
            "the gateway accepted the call twice".to_owned(),
        ]
    );
}

#[test]
fn a_stream_that_broke_after_the_call_was_accepted_ends_it_interrupted_and_never_says_it_did_not_run()
 {
    let failure = Failure::interrupted(Interruption::StreamLost {
        cause: StreamBroken::Closed,
    });

    assert_eq!(failure.code(), OutcomeCode::StreamInterrupted);
    assert_eq!(failure.executed(), Executed::Unknown);
    assert_eq!(failure.reject_reason(), RejectReason::Unspecified);
    assert_eq!(
        chain(&failure),
        vec![
            "the call ended STREAM_INTERRUPTED, executed UNKNOWN".to_owned(),
            "the call's stream broke, and a streaming call is never recovered".to_owned(),
            "the gateway closed the call's stream without a final frame".to_owned(),
        ]
    );
}
