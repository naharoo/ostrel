//! Every refusal of a write route, whatever its branch, leaves a record naming the action and `denied`.

use axum::http::{Method, StatusCode};
use serde_json::json;

use super::*;
use crate::admin_api::test_support::{
    CapturedLog, admin_token, app_writing, operator_token, scripted_write, send_full,
    unreachable_writes,
};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const REASON: &str = "the orders contract is being replaced";

/// Sends the request over writes the first two of which answer what the test scripts and none of the others
/// may be reached, and gives the status and the log written meanwhile.
async fn sent(
    method: Method,
    path: &str,
    token: &ostrel_auth::token_issuers::BearerToken,
    body: Option<String>,
    writes: AdminWrites,
) -> (StatusCode, String) {
    let app = app_writing(writes);
    let log = CapturedLog::default();
    let (status, _content_type, _text) = {
        let _guard = log.guard();
        send_full(
            app,
            method,
            path,
            token,
            body.as_ref().map(|_| "application/json"),
            body.map(String::into_bytes),
        )
        .await
    };
    (status, log.text())
}

fn assert_denied(audited: &str, action: &str, case: &str) {
    assert!(
        audited.contains(&format!("action={action} ")) && audited.contains("outcome=denied"),
        "{case}: {audited}"
    );
}

#[tokio::test]
async fn every_refusal_of_a_call_cancel_is_recorded_as_denied() {
    let operator = operator_token();
    for (case, path, body, status) in [
        (
            "a malformed id",
            "/api/v1/calls/not-a-call:cancel".to_owned(),
            Some(json!({"reason": REASON}).to_string()),
            StatusCode::NOT_FOUND,
        ),
        (
            "a post that is not a cancel",
            format!("/api/v1/calls/{CALL}"),
            Some(json!({"reason": REASON}).to_string()),
            StatusCode::NOT_FOUND,
        ),
        (
            "another verb",
            format!("/api/v1/calls/{CALL}:detach"),
            Some(json!({"reason": REASON}).to_string()),
            StatusCode::NOT_FOUND,
        ),
        (
            "an unknown member",
            format!("/api/v1/calls/{CALL}:cancel"),
            Some(json!({"reason": REASON, "by": "me"}).to_string()),
            StatusCode::BAD_REQUEST,
        ),
        (
            "no reason",
            format!("/api/v1/calls/{CALL}:cancel"),
            Some(json!({}).to_string()),
            StatusCode::BAD_REQUEST,
        ),
        (
            "a reason too long",
            format!("/api/v1/calls/{CALL}:cancel"),
            Some(json!({"reason": "x".repeat(257)}).to_string()),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let (answered, audited) =
            sent(Method::POST, &path, &operator, body, unreachable_writes()).await;

        assert_eq!(answered, status, "{case}");
        assert_denied(&audited, "call.cancelled", case);
    }
}

#[tokio::test]
async fn every_refusal_of_a_bulk_cancel_is_recorded_as_denied() {
    let operator = operator_token();
    for (case, body) in [
        (
            "an op that is no op",
            json!({"op": "nonsense", "reason": REASON}),
        ),
        (
            "a state that is no state",
            json!({"state": "SLEEPING", "reason": REASON}),
        ),
        (
            "a member that is not text",
            json!({"tenant": 5, "reason": REASON}),
        ),
        (
            "an unknown member",
            json!({"op": "acme.orders.v1.Orders/Create", "who": "me", "reason": REASON}),
        ),
        ("a body that is not an object", json!([1, 2])),
        ("no reason", json!({"op": "acme.orders.v1.Orders/Create"})),
    ] {
        let (answered, audited) = sent(
            Method::POST,
            "/api/v1/calls:cancel",
            &operator,
            Some(body.to_string()),
            unreachable_writes(),
        )
        .await;

        assert_eq!(answered, StatusCode::BAD_REQUEST, "{case}");
        assert_denied(&audited, "call.bulk_cancelled", case);
    }
}

#[tokio::test]
async fn a_malformed_registration_id_is_recorded_as_denied() {
    let (answered, audited) = sent(
        Method::DELETE,
        "/api/v1/registrations/not-a-registration",
        &operator_token(),
        None,
        unreachable_writes(),
    )
    .await;

    assert_eq!(answered, StatusCode::NOT_FOUND);
    assert_denied(&audited, "registration.force_removed", "a malformed id");
}

#[tokio::test]
async fn every_refusal_of_a_contract_deletion_is_recorded_as_denied() {
    for (case, path, answer, status) in [
        (
            "a malformed package",
            "/api/v1/contracts/Not_A_Package",
            None,
            StatusCode::NOT_FOUND,
        ),
        (
            "a contract changed twice meanwhile",
            "/api/v1/contracts/acme.orders.v1",
            Some(ContractDeletion::Conflict),
            StatusCode::CONFLICT,
        ),
    ] {
        let (delete_contract, _commands) = scripted_write(move || {
            Ok(answer.clone().expect("the malformed package asks no write"))
        });
        let (answered, audited) = sent(
            Method::DELETE,
            path,
            &admin_token(),
            None,
            AdminWrites {
                delete_contract,
                ..unreachable_writes()
            },
        )
        .await;

        assert_eq!(answered, status, "{case}");
        assert_denied(&audited, "contract.deleted", case);
    }
}
