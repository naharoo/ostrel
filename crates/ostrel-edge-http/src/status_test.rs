use axum::body::to_bytes;
use axum::http::header::WWW_AUTHENTICATE;
use ostrel_gateway_proto::detail_code::{
    ACCEPT_UNSUPPORTED, CONTENT_TYPE_UNSUPPORTED, METHOD_NOT_ALLOWED, PATTERN_UNSUPPORTED,
};
use ostrel_gateway_proto::ostrel::gateway::v1::{AppError, Executed, OutcomeCode, RejectReason};
use serde_json::json;

use super::*;

fn outcome(code: OutcomeCode) -> Outcome {
    Outcome {
        code: code.into(),
        executed: Executed::No.into(),
        ..Outcome::default()
    }
}

fn rejected(reason: RejectReason, detail_code: &str) -> Outcome {
    Outcome {
        reject_reason: reason.into(),
        detail_code: detail_code.to_owned(),
        ..outcome(OutcomeCode::Rejected)
    }
}

fn status(outcome: &Outcome) -> Option<u16> {
    status_of(outcome).map(|status| status.as_u16())
}

#[test]
fn every_outcome_code_has_the_status_of_the_table() {
    let table = [
        (OutcomeCode::Ok, Some(200)),
        (OutcomeCode::AppError, Some(422)),
        (OutcomeCode::Throttled, Some(429)),
        (OutcomeCode::Overloaded, Some(503)),
        (OutcomeCode::NoResponders, Some(503)),
        (OutcomeCode::Unavailable, Some(503)),
        (OutcomeCode::ResponderLost, Some(502)),
        (OutcomeCode::ResponderFailed, Some(502)),
        (OutcomeCode::DeadlineExceeded, Some(504)),
        (OutcomeCode::Cancelled, Some(409)),
        (OutcomeCode::StreamInterrupted, None),
        (OutcomeCode::Incomplete, Some(502)),
        (OutcomeCode::IdempotencyConflict, Some(409)),
        (OutcomeCode::ResultExpired, Some(410)),
        (OutcomeCode::Internal, Some(500)),
    ];
    for (code, expected) in table {
        assert_eq!(status(&outcome(code)), expected, "{code:?}");
    }
}

#[test]
fn every_rejection_reason_has_the_status_of_the_table() {
    let table = [
        (RejectReason::Unauthenticated, 401),
        (RejectReason::PermissionDenied, 403),
        (RejectReason::InvalidArgument, 400),
        (RejectReason::NotFound, 404),
        (RejectReason::PayloadTooLarge, 413),
        (RejectReason::PolicyInvalid, 503),
        (RejectReason::IncompatibleContract, 502),
        (RejectReason::SdkUnsupported, 502),
    ];
    for (reason, expected) in table {
        assert_eq!(status(&rejected(reason, "")), Some(expected), "{reason:?}");
    }
}

#[test]
fn an_unsupported_rejection_is_told_by_its_detail_code() {
    let table = [
        (CONTENT_TYPE_UNSUPPORTED, 415),
        (PATTERN_UNSUPPORTED, 400),
        (ACCEPT_UNSUPPORTED, 406),
        (METHOD_NOT_ALLOWED, 405),
        ("", 400),
    ];
    for (detail_code, expected) in table {
        assert_eq!(
            status(&rejected(RejectReason::Unsupported, detail_code)),
            Some(expected),
            "{detail_code:?}"
        );
    }
}

#[test]
fn a_rejection_that_names_no_reason_is_an_internal_error() {
    assert_eq!(status(&outcome(OutcomeCode::Rejected)), Some(500));
}

#[test]
fn a_detail_code_does_not_move_a_rejection_that_is_not_unsupported() {
    assert_eq!(
        status(&rejected(RejectReason::NotFound, CONTENT_TYPE_UNSUPPORTED)),
        Some(404)
    );
}

async fn document(response: Response) -> serde_json::Value {
    serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap()
}

fn header_of(response: &Response, name: &str) -> Option<String> {
    response
        .headers()
        .get(name)
        .map(|value| value.to_str().unwrap().to_owned())
}

#[tokio::test]
async fn a_problem_carries_the_document_of_the_specification_and_the_headers_that_name_the_outcome()
{
    let lost = Outcome {
        executed: Executed::Unknown.into(),
        detail: "the responder stopped heartbeating".to_owned(),
        attempts: 2,
        call_id: "c_01J".to_owned(),
        ..outcome(OutcomeCode::ResponderLost)
    };

    let response = problem(&lost, &ProblemExtras::default());

    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(
        header_of(&response, "content-type").as_deref(),
        Some("application/problem+json")
    );
    assert_eq!(
        header_of(&response, "ostrel-call-id").as_deref(),
        Some("c_01J")
    );
    assert_eq!(
        header_of(&response, "ostrel-outcome").as_deref(),
        Some("RESPONDER_LOST")
    );
    assert_eq!(
        header_of(&response, "ostrel-attempts").as_deref(),
        Some("2")
    );
    assert_eq!(
        document(response).await,
        json!({
            "type": "urn:ostrel:outcome:RESPONDER_LOST",
            "title": "Responder lost",
            "status": 502,
            "detail": "the responder stopped heartbeating",
            "callId": "c_01J",
            "outcome": {
                "code": "RESPONDER_LOST", "executed": "UNKNOWN", "detailCode": "", "attempts": 2
            },
            "appError": null,
            "retryAfterMs": null
        })
    );
}

#[tokio::test]
async fn a_problem_of_a_call_that_has_no_id_names_none_and_sets_no_header_for_it() {
    let response = problem(
        &rejected(RejectReason::NotFound, ""),
        &ProblemExtras::default(),
    );

    assert_eq!(header_of(&response, "ostrel-call-id"), None);
    assert_eq!(header_of(&response, "ostrel-attempts"), None);
    let document = document(response).await;
    assert_eq!(document["callId"], json!(null));
    assert_eq!(document["type"], json!("urn:ostrel:outcome:REJECTED"));
    assert_eq!(
        document["outcome"],
        json!({"code": "REJECTED", "executed": "NO", "detailCode": "", "attempts": 0, "rejectReason": "NOT_FOUND"})
    );
}

#[tokio::test]
async fn an_unauthenticated_problem_offers_the_bearer_scheme() {
    let response = problem(
        &rejected(RejectReason::Unauthenticated, ""),
        &ProblemExtras::default(),
    );

    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        header_of(&response, WWW_AUTHENTICATE.as_str()).as_deref(),
        Some("Bearer")
    );
}

#[tokio::test]
async fn a_throttled_or_overloaded_problem_says_when_to_retry_in_whole_seconds_rounded_up() {
    let table = [
        (OutcomeCode::Throttled, 1_500, "2", 429),
        (OutcomeCode::Throttled, 2_000, "2", 429),
        (OutcomeCode::Throttled, 1, "1", 429),
        (OutcomeCode::Overloaded, 7_000, "7", 503),
    ];
    for (code, millis, seconds, status) in table {
        let throttled = Outcome {
            retry_after: Some(prost_types::Duration {
                seconds: millis / 1_000,
                nanos: i32::try_from(millis % 1_000 * 1_000_000).unwrap(),
            }),
            ..outcome(code)
        };

        let response = problem(&throttled, &ProblemExtras::default());

        assert_eq!(response.status().as_u16(), status);
        assert_eq!(
            header_of(&response, "retry-after").as_deref(),
            Some(seconds),
            "{millis}ms"
        );
        assert_eq!(document(response).await["retryAfterMs"], json!(millis));
    }
}

#[tokio::test]
async fn a_problem_that_names_no_retry_time_sets_no_retry_after() {
    let response = problem(&outcome(OutcomeCode::Throttled), &ProblemExtras::default());

    assert_eq!(header_of(&response, "retry-after"), None);
    assert_eq!(document(response).await["retryAfterMs"], json!(null));
}

#[tokio::test]
async fn a_declared_error_is_told_as_its_type_its_message_and_its_payload_decoded() {
    let failed = Outcome {
        app_error: Some(AppError {
            r#type: "acme.orders.v1.OutOfStock".to_owned(),
            payload: vec![1, 2, 3],
            retryable: true,
            message: "no stock".to_owned(),
        }),
        executed: Executed::Yes.into(),
        ..outcome(OutcomeCode::AppError)
    };
    let extras = ProblemExtras {
        app_error_payload: Some(json!({"sku": "A-1"})),
        ..ProblemExtras::default()
    };

    let response = problem(&failed, &extras);

    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        document(response).await["appError"],
        json!({
            "type": "acme.orders.v1.OutOfStock",
            "message": "no stock",
            "retryable": true,
            "payload": {"sku": "A-1"}
        })
    );
}

#[tokio::test]
async fn a_declared_error_whose_payload_cannot_be_decoded_shows_none() {
    let failed = Outcome {
        app_error: Some(AppError {
            r#type: "acme.orders.v1.Unknown".to_owned(),
            payload: vec![1],
            retryable: false,
            message: "m".to_owned(),
        }),
        ..outcome(OutcomeCode::AppError)
    };

    let response = problem(&failed, &ProblemExtras::default());

    assert_eq!(
        document(response).await["appError"],
        json!({"type": "acme.orders.v1.Unknown", "message": "m", "retryable": false, "payload": null})
    );
}

#[tokio::test]
async fn an_incomplete_broadcast_lists_its_branches() {
    let branches = json!([{"group": "eu", "outcome": {"code": "OK"}, "result": {"id": "o-1"}}]);
    let extras = ProblemExtras {
        branches: Some(branches.clone()),
        ..ProblemExtras::default()
    };

    let response = problem(&outcome(OutcomeCode::Incomplete), &extras);

    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(document(response).await["branches"], branches);
}

#[tokio::test]
async fn a_problem_without_branches_has_no_branches_key() {
    let response = problem(
        &outcome(OutcomeCode::Unavailable),
        &ProblemExtras::default(),
    );

    assert_eq!(document(response).await.get("branches"), None);
}

#[tokio::test]
async fn an_outcome_that_never_answers_a_request_is_told_as_an_internal_error() {
    let response = problem(
        &outcome(OutcomeCode::StreamInterrupted),
        &ProblemExtras::default(),
    );

    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

#[tokio::test]
async fn a_retry_time_under_a_millisecond_over_a_whole_second_is_rounded_up_so_a_retry_is_never_early()
 {
    let throttled = Outcome {
        retry_after: Some(prost_types::Duration {
            seconds: 1,
            nanos: 1,
        }),
        ..outcome(OutcomeCode::Throttled)
    };

    let response = problem(&throttled, &ProblemExtras::default());

    assert_eq!(header_of(&response, "retry-after").as_deref(), Some("2"));
    assert_eq!(document(response).await["retryAfterMs"], json!(1_001));
}
