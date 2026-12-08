//! What a generated stub can say through the public api alone when it stands in for a call's result.

use ostrel_sdk::{CallError, Executed, Failure, Interruption, OutcomeCode, RejectReason};

#[test]
fn a_stub_refuses_a_request_through_the_public_api_without_claiming_it_ran() {
    let refused: CallError<()> =
        CallError::Ostrel(Failure::interrupted(Interruption::InvalidRequest {
            detail:
                "the idempotency key field `order_id` of `acme.orders.v1.Orders/Create` is empty"
                    .to_owned(),
        }));

    assert_eq!(refused.executed(), Executed::No);
    let CallError::Ostrel(failure) = refused else {
        panic!("a refused request is no error the op declares");
    };
    assert_eq!(failure.code(), OutcomeCode::Rejected);
    assert_eq!(failure.reject_reason(), RejectReason::InvalidArgument);
}

#[test]
fn a_stub_reports_a_result_it_cannot_read_through_the_public_api_as_executed() {
    for interruption in [
        Interruption::UnreadableResponse {
            reason: "the response does not decode".to_owned(),
            executed: Executed::Yes,
        },
        Interruption::UndeclaredError {
            type_name: "acme.orders.v1.Teapot".to_owned(),
            executed: Executed::Yes,
        },
    ] {
        let unreadable: CallError<()> = CallError::Ostrel(Failure::interrupted(interruption));

        assert_eq!(unreadable.executed(), Executed::Yes);
    }
}

#[test]
fn a_result_the_sdk_cannot_read_reports_the_execution_its_outcome_carried() {
    for executed in [Executed::No, Executed::Unknown, Executed::Yes] {
        for interruption in [
            Interruption::UnreadableResponse {
                reason: "the error does not decode".to_owned(),
                executed,
            },
            Interruption::UndeclaredError {
                type_name: "acme.orders.v1.Teapot".to_owned(),
                executed,
            },
        ] {
            let failure = Failure::interrupted(interruption);

            assert_eq!(failure.executed(), executed);
            assert_eq!(CallError::<()>::Ostrel(failure).executed(), executed);
        }
    }
}
