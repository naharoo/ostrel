//! The trace a request belongs to, read from its `traceparent`, is the trace of the audit records it makes.

use axum::http::{Method, StatusCode};
use ostrel_gateway_proto::identifiers::RegId;

use super::test_support::{
    CapturedLog, app_writing, forged_token, operator_token, scripted_write, send_raw,
    unreachable_writes,
};
use super::*;

const TRACEPARENT: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
const TRACE_ID: &str = "0af7651916cd43dd8448eb211c80319c";
const SPAN_ID: &str = "b7ad6b7169203331";
const PATH: &str = "/api/v1/registrations/r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";

fn removing() -> Router {
    let (remove_registration, _commands) = scripted_write(|| {
        Ok(Some(RemovedRegistration {
            reg_id: "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01"
                .parse::<RegId>()
                .unwrap(),
            client_id: "orders-app".to_owned(),
            group: "blue".to_owned(),
            ops: vec!["acme.orders.v1.Orders/Create".to_owned()],
        }))
    });
    app_writing(AdminWrites {
        remove_registration,
        ..unreachable_writes()
    })
}

/// The audit line of the request `traceparent` rides on, and the line's trace and span ids.
async fn audited(traceparent: Option<&str>, token_ok: bool) -> (StatusCode, String) {
    let log = CapturedLog::default();
    let guard = log.guard();
    let bearer = if token_ok {
        format!("Bearer {}", operator_token().expose())
    } else {
        format!("Bearer {}", forged_token().expose())
    };
    let mut headers = vec![("authorization", bearer.as_str())];
    if let Some(value) = traceparent {
        headers.push(("traceparent", value));
    }
    let (status, _headers, _body) =
        send_raw(removing(), Method::DELETE, PATH, &headers, [10, 0, 0, 1]).await;
    drop(guard);
    let line = log
        .text()
        .lines()
        .find(|line| line.contains("ostrel::audit"))
        .unwrap_or_else(|| panic!("no audit line in {}", log.text()))
        .to_owned();
    (status, line)
}

#[tokio::test]
async fn an_audited_write_takes_the_trace_and_span_of_the_request_that_made_it() {
    let (status, line) = audited(Some(TRACEPARENT), true).await;

    assert_eq!(status, StatusCode::OK);
    assert!(line.contains("action=registration.force_removed"), "{line}");
    assert!(line.contains(&format!("trace_id={TRACE_ID} ")), "{line}");
    assert!(line.contains(&format!("span_id={SPAN_ID} ")), "{line}");
}

#[tokio::test]
async fn a_refusal_takes_the_trace_of_its_request_too() {
    let (status, line) = audited(Some(TRACEPARENT), false).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(line.contains("action=control.denied"), "{line}");
    assert!(line.contains(&format!("trace_id={TRACE_ID} ")), "{line}");
}

#[tokio::test]
async fn a_request_with_no_traceparent_leaves_the_trace_empty() {
    let (_status, line) = audited(None, true).await;

    assert!(line.contains("trace_id= "), "{line}");
    assert!(line.contains("span_id= "), "{line}");
}

#[tokio::test]
async fn a_traceparent_that_is_not_one_is_not_a_trace() {
    for malformed in [
        "",
        "garbage",
        "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331",
        "00-0af7651916cd43dd8448eb211c80319-b7ad6b7169203331-01",
        "00-0af7651916cd43dd8448eb211c80319cc-b7ad6b7169203331-01",
        "00-0af7651916cd43dd8448eb211c80319c-b7ad6b716920333-01",
        "00-0AF7651916CD43DD8448EB211C80319C-b7ad6b7169203331-01",
        "00-0af7651916cd43dd8448eb211c80319g-b7ad6b7169203331-01",
        "00-00000000000000000000000000000000-b7ad6b7169203331-01",
        "00-0af7651916cd43dd8448eb211c80319c-0000000000000000-01",
        "ff-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
        "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-0",
        "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01-extra",
        " 00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
    ] {
        let (_status, line) = audited(Some(malformed), true).await;

        assert!(line.contains("trace_id= "), "{malformed:?}: {line}");
    }
}

#[tokio::test]
async fn a_later_version_of_the_header_is_read_by_its_first_four_fields() {
    let (_status, line) = audited(
        Some("01-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01-what-comes-next"),
        true,
    )
    .await;

    assert!(line.contains(&format!("trace_id={TRACE_ID} ")), "{line}");
}
