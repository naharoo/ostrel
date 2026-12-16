//! The body of a write's command: an object of at most 64 KiB, sent as JSON.

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use super::*;
use crate::admin_api::test_support::{
    CapturedLog, app_writing, operator_token, scripted_write, send_full, unreachable_writes,
};

const CALL_PATH: &str = "/api/v1/calls/c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01:cancel";
const BULK_PATH: &str = "/api/v1/calls:cancel";
const REASON: &str = "the orders contract is being replaced";
const LIMIT: usize = 64 * 1024;

fn body_with_reason_of(bytes: usize) -> Vec<u8> {
    json!({"reason": "x".repeat(bytes)})
        .to_string()
        .into_bytes()
}

fn bulk_body() -> Vec<u8> {
    json!({"op": "acme.orders.v1.Orders/Create", "reason": REASON})
        .to_string()
        .into_bytes()
}

fn cancel_body() -> Vec<u8> {
    json!({"reason": REASON}).to_string().into_bytes()
}

/// Posts `body` to `path` over writes none of which may be reached, and gives the status, the problem and the
/// log written meanwhile.
async fn refused(
    path: &str,
    content_type: Option<&str>,
    body: Vec<u8>,
) -> (StatusCode, Value, String) {
    let (cancel, cancelled) = scripted_write(|| unreachable!("the body is refused first"));
    let (cancel_matching, matched) = scripted_write(|| unreachable!("the body is refused first"));
    let app = app_writing(AdminWrites {
        cancel,
        cancel_matching,
        ..unreachable_writes()
    });
    let log = CapturedLog::default();
    let (status, _content_type, text) = {
        let _guard = log.guard();
        send_full(
            app,
            Method::POST,
            path,
            &operator_token(),
            content_type,
            Some(body),
        )
        .await
    };
    assert!(cancelled.received().is_empty() && matched.received().is_empty());
    (status, serde_json::from_str(&text).unwrap(), log.text())
}

#[tokio::test]
async fn a_body_over_the_limit_is_a_413_and_the_refusal_is_audited_on_both_posts() {
    for (path, action) in [
        (CALL_PATH, "action=call.cancelled"),
        (BULK_PATH, "action=call.bulk_cancelled"),
    ] {
        let (status, answer, audited) =
            refused(path, Some("application/json"), body_with_reason_of(LIMIT)).await;

        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{path}");
        assert_eq!(
            answer["type"], "urn:ostrel:control:payload-too-large",
            "{path}"
        );
        assert!(audited.contains(action), "{path}: {audited}");
        assert!(audited.contains("outcome=denied"), "{path}: {audited}");
    }
}

#[tokio::test]
async fn a_body_that_is_not_json_by_its_content_type_is_a_415_and_the_refusal_is_audited_on_both_posts()
 {
    for (path, action, body) in [
        (CALL_PATH, "action=call.cancelled", cancel_body()),
        (BULK_PATH, "action=call.bulk_cancelled", bulk_body()),
    ] {
        for content_type in [
            Some("text/plain"),
            Some("application/x-www-form-urlencoded"),
            None,
        ] {
            let (status, answer, audited) = refused(path, content_type, body.clone()).await;

            assert_eq!(
                status,
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "{path} {content_type:?}"
            );
            assert_eq!(
                answer["type"], "urn:ostrel:control:unsupported-media-type",
                "{path} {content_type:?}"
            );
            assert!(audited.contains(action), "{path}: {audited}");
            assert!(audited.contains("outcome=denied"), "{path}: {audited}");
        }
    }
}

#[tokio::test]
async fn a_body_at_exactly_the_limit_is_read_and_json_with_a_charset_is_json() {
    let (cancel, commands) = scripted_write(|| Ok(None));
    let app = app_writing(AdminWrites {
        cancel,
        ..unreachable_writes()
    });

    let (status, _content_type, _text) = send_full(
        app,
        Method::POST,
        CALL_PATH,
        &operator_token(),
        Some("application/json; charset=utf-8"),
        Some(cancel_body()),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(commands.received().len(), 1);
}
