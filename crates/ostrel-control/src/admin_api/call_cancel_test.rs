use axum::http::StatusCode;
use ostrel_core::cancellation::CancelReason;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    CapturedLog, Commands, admin_token, app_writing, operator_token, post_json, roleless_token,
    scripted_write, unreachable_writes, viewer_token,
};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const PATH: &str = "/api/v1/calls/c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01:cancel";
const SPAN: &str = "00f067aa0ba902b7";
const TRACE: &str = "4bf92f3577b34da6a3ce929d0e0e4736";
const REASON: &str = "the orders contract is being replaced";

type CancelCommand = (CallId, String, CancelReason);

fn call_id() -> CallId {
    CALL.parse().unwrap()
}

fn cancelled() -> Outcome {
    Outcome {
        code: OutcomeCode::Cancelled.into(),
        executed: Executed::No.into(),
        attempts: 0,
        call_id: CALL.to_owned(),
        ..Outcome::default()
    }
}

fn cancelling(
    answer: impl Fn() -> Result<Option<CancelAnswer>, WriteError> + Send + Sync + 'static,
) -> (Router, Commands<CancelCommand>) {
    let (cancel, commands) = scripted_write(answer);
    (
        app_writing(AdminWrites {
            cancel,
            ..unreachable_writes()
        }),
        commands,
    )
}

fn finished() -> CancelAnswer {
    CancelAnswer {
        call_id: call_id(),
        outcome: Some(cancelled()),
        made: true,
        trace_id: TRACE.to_owned(),
        span_id: SPAN.to_owned(),
    }
}

fn body() -> String {
    json!({"reason": REASON}).to_string()
}

#[tokio::test]
async fn an_operator_cancel_reaches_the_write_with_the_operators_subject_and_the_reason() {
    let (app, commands) = cancelling(|| Ok(Some(finished())));

    let (status, _body) = post_json(app, PATH, &operator_token(), &body()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        commands.received(),
        vec![(
            call_id(),
            "control:olga".to_owned(),
            CancelReason::try_from(REASON.to_owned()).unwrap()
        )]
    );
}

#[tokio::test]
async fn an_admin_may_cancel_too() {
    let (app, commands) = cancelling(|| Ok(Some(finished())));

    let (status, _body) = post_json(app, PATH, &admin_token(), &body()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(commands.received().len(), 1);
}

#[tokio::test]
async fn a_call_the_cancel_finished_answers_its_outcome() {
    let (app, _commands) = cancelling(|| Ok(Some(finished())));

    let (status, answer) = post_json(app, PATH, &operator_token(), &body()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        answer,
        json!({
            "callId": CALL,
            "made": true,
            "state": "COMPLETED",
            "outcome": {"code": "CANCELLED", "executed": "NO", "attempts": 0},
        })
    );
}

#[tokio::test]
async fn a_call_the_cancel_is_stopping_answers_that_it_is_running_and_asked_to_stop() {
    let (app, _commands) = cancelling(|| {
        Ok(Some(CancelAnswer {
            call_id: call_id(),
            outcome: None,
            made: true,
            trace_id: String::new(),
            span_id: String::new(),
        }))
    });

    let (status, answer) = post_json(app, PATH, &operator_token(), &body()).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        answer,
        json!({"callId": CALL, "state": "RUNNING", "cancelRequested": true, "made": true})
    );
}

#[tokio::test]
async fn an_unknown_call_is_not_found_and_the_refusal_is_audited() {
    let (app, _commands) = cancelling(|| Ok(None));
    let log = CapturedLog::default();

    let (status, answer) = {
        let _guard = log.guard();
        post_json(app, PATH, &operator_token(), &body()).await
    };

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(answer["detail"], "no call has this id");
    let audited = log.text();
    assert!(audited.contains("action=call.cancelled"), "{audited}");
    assert!(audited.contains(&format!("target={CALL}")), "{audited}");
    assert!(audited.contains("subject=olga"), "{audited}");
    assert!(audited.contains("outcome=denied"), "{audited}");
    assert!(audited.contains("detail=no call has this id"), "{audited}");
}

#[tokio::test]
async fn a_malformed_id_or_a_path_that_is_not_a_cancel_is_not_found_and_nothing_is_written() {
    for path in [
        "/api/v1/calls/nope:cancel",
        "/api/v1/calls/c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01",
        "/api/v1/calls/c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01:detach",
    ] {
        let (app, commands) = cancelling(|| Ok(Some(finished())));

        let (status, answer) = post_json(app, path, &operator_token(), &body()).await;

        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(answer["detail"], "no call has this id", "{path}");
        assert_eq!(commands.received(), Vec::new(), "{path}");
    }
}

#[tokio::test]
async fn a_body_that_is_not_a_reason_is_refused_naming_what_is_wrong_and_nothing_is_written() {
    let too_long = json!({"reason": "x".repeat(257)}).to_string();
    for (sent, detail) in [
        ("", "the request body is not valid JSON: "),
        ("{}", "the request names no `reason`"),
        (r#"{"reason": 3}"#, "the request's `reason` is not a string"),
        (
            r#"{"reason": "a", "force": true}"#,
            "the request has an unknown field `force`",
        ),
        (
            too_long.as_str(),
            "the request's `reason` has 257 characters, more than 256",
        ),
    ] {
        let (app, commands) = cancelling(|| Ok(Some(finished())));

        let (status, answer) = post_json(app, PATH, &operator_token(), sent).await;

        assert_eq!(status, StatusCode::BAD_REQUEST, "{sent}");
        assert!(
            answer["detail"].as_str().unwrap().starts_with(detail),
            "{sent}: {answer}"
        );
        assert_eq!(commands.received(), Vec::new(), "{sent}");
    }
}

#[tokio::test]
async fn a_reason_of_exactly_256_characters_is_taken() {
    let (app, commands) = cancelling(|| Ok(Some(finished())));
    let longest = json!({"reason": "x".repeat(256)}).to_string();

    let (status, _answer) = post_json(app, PATH, &operator_token(), &longest).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(commands.received().len(), 1);
}

#[tokio::test]
async fn a_viewer_or_a_roleless_token_is_refused_and_the_refusal_names_the_action_and_the_target() {
    for (token, subject, grants) in [
        (viewer_token(), "ann", Some("viewer")),
        (roleless_token(), "sam", None),
    ] {
        let (app, commands) = cancelling(|| Ok(Some(finished())));
        let log = CapturedLog::default();

        let (status, _answer) = {
            let _guard = log.guard();
            post_json(app, PATH, &token, &body()).await
        };

        assert_eq!(status, StatusCode::FORBIDDEN, "{subject}");
        assert_eq!(commands.received(), Vec::new(), "{subject}");
        let audited = log.text();
        assert!(audited.contains("action=control.denied"), "{audited}");
        assert!(audited.contains(&format!("subject={subject}")), "{audited}");
        assert!(audited.contains("outcome=denied"), "{audited}");
        if let Some(grants) = grants {
            assert!(
                audited.contains(&format!(
                    "detail=POST {PATH} needs the `operator` role and the bearer token grants `{grants}`"
                )),
                "{audited}"
            );
        }
    }
}

#[tokio::test]
async fn an_accepted_cancel_is_audited_with_who_what_and_why() {
    let (app, _commands) = cancelling(|| Ok(Some(finished())));
    let log = CapturedLog::default();

    let (_status, _answer) = {
        let _guard = log.guard();
        post_json(app, PATH, &operator_token(), &body()).await
    };

    let audited = log.text();
    assert!(
        audited.contains(&format!(
            "surface=admin_api subject=olga client_id= ip=10.0.0.1 action=call.cancelled target={CALL} outcome=accepted"
        )),
        "{audited}"
    );
    assert!(
        audited.contains(&format!("details=reason={REASON}")),
        "{audited}"
    );
}

#[tokio::test]
async fn a_cancel_the_backend_did_not_take_is_answered_as_it_failed_and_audited_as_not_done() {
    for (error, status) in [
        (
            WriteError::Unavailable("the Backend did not answer".to_owned()),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            WriteError::Internal("the cancel could not be made".to_owned()),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ] {
        let detail = error.to_string();
        let (app, _commands) = cancelling(move || Err(error.clone()));
        let log = CapturedLog::default();

        let (answered, body_answer) = {
            let _guard = log.guard();
            post_json(app, PATH, &operator_token(), &body()).await
        };

        assert_eq!(answered, status);
        assert_eq!(body_answer["detail"], detail);
        let audited = log.text();
        assert!(audited.contains("action=call.cancelled"), "{audited}");
        assert!(audited.contains("outcome=denied"), "{audited}");
        assert!(audited.contains(&format!("detail={detail}")), "{audited}");
    }
}

#[tokio::test]
async fn an_operators_cancel_is_audited_in_the_trace_of_the_call_it_cancelled() {
    let (app, _commands) = cancelling(|| Ok(Some(finished())));
    let log = CapturedLog::default();

    let (status, _answer) = {
        let _guard = log.guard();
        post_json(app, PATH, &operator_token(), &body()).await
    };

    assert_eq!(status, StatusCode::OK);
    let audited = log.text();
    assert!(audited.contains("action=call.cancelled"), "{audited}");
    assert!(
        audited.contains(&format!("trace_id={TRACE} span_id={SPAN}")),
        "{audited}"
    );
}
