use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::header::AUTHORIZATION;
use axum::http::{Method, Request, StatusCode};
use bytes::Bytes;
use ostrel_core::audit::AuditLog;
use ostrel_core::call_listing::{
    AttemptRecord, BranchRecord, CallRecord, CallState, CancelMark, CollectRule, DecidedOutcome,
    DispatchedAttempt, ForwardedToken, SessionId, SpanId, StoppingMark,
};
use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId, GroupName, RegId};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AppError, BranchResult, Executed, Outcome, OutcomeCode, Progress, TraceContext,
};
use ostrel_proto::ostrel::internal::v1::CallRecordInit;
use ostrel_values::{NodeId, Ts};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::*;
use crate::admin_api::test_support::assert_refused_for_want_of_a_role;
use crate::admin_api::test_support::{
    Queries, control_auth, now, scripted_check, scripted_push, scripted_read, unreachable_reads,
    unreachable_writes, viewer_token,
};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e01";
const REG: &str = "r_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e11";
const NODE: &str = "n_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e21";
const OP: &str = "acme.orders.v1.Orders/Create";
const USER_TOKEN: &[u8] = b"user-token-eyJhbGciOiJub25lIn0.planted";
const REQUEST_PAYLOAD: &[u8] = b"request-card-4111111111111111";
const FORWARD_BLOB: &[u8] = b"forward-blob-planted";
const METADATA_BLOB: &[u8] = b"metadata-blob-planted";
const ERROR_PAYLOAD: &[u8] = b"error-payload-planted";
const ERROR_MESSAGE: &str = "error-message-planted";
const PROGRESS_MESSAGE: &str = "progress-message-planted";
const BRANCH_PAYLOAD: &[u8] = b"branch-payload-planted";
const TRACESTATE: &str = "tracestate-planted";
const BAGGAGE: &str = "baggage-planted";
const SESSION: &str = "session-id-planted";
const USER_ATTRIBUTE: &str = "user-attribute-planted";

fn ts(micros: i64) -> Ts {
    Ts::try_from(micros).unwrap()
}

fn span(number: u64) -> SpanId {
    SpanId::from_nonzero(std::num::NonZeroU64::new(number).unwrap())
}

fn attempt_number(number: u32) -> AttemptNumber {
    AttemptNumber::try_from(number).unwrap()
}

fn ok_outcome() -> Outcome {
    Outcome {
        code: OutcomeCode::Ok as i32,
        executed: Executed::Yes as i32,
        attempts: 2,
        ..Outcome::default()
    }
}

fn failed_outcome() -> Outcome {
    Outcome {
        code: OutcomeCode::AppError as i32,
        executed: Executed::Yes as i32,
        app_error: Some(AppError {
            r#type: "card_declined".to_owned(),
            payload: ERROR_PAYLOAD.to_vec(),
            retryable: true,
            message: ERROR_MESSAGE.to_owned(),
        }),
        attempts: 1,
        ..Outcome::default()
    }
}

fn first_attempt() -> AttemptRecord {
    AttemptRecord {
        redelivered: false,
        attempt: attempt_number(1),
        group: "billing".parse::<GroupName>().unwrap(),
        reg_id: REG.parse::<RegId>().unwrap(),
        client_id: "billing-svc".to_owned(),
        session_id: SessionId::try_from(SESSION).unwrap(),
        node_id: NODE.parse::<NodeId>().unwrap(),
        labels: [("zone".to_owned(), "a".to_owned())].into_iter().collect(),
        claimed_at: ts(1_800_000_001_000_000),
        lease_expires_at: ts(1_800_000_011_000_000),
        stopping: Some(StoppingMark {
            reason: "operator cancel".to_owned(),
            since: ts(1_800_000_002_000_000),
        }),
        outcome: Some(failed_outcome()),
        ended_at: Some(ts(1_800_000_003_000_000)),
        span_id: span(0xa1),
    }
}

fn unicast_branch() -> BranchRecord {
    BranchRecord {
        scheduled_retries: Vec::new(),
        branch: Branch::Unicast,
        state: CallState::Completed,
        current_attempt: attempt_number(2),
        retries: 1,
        redeliveries: 0,
        pending_outcome: Some(failed_outcome()),
        outcome: Some(ok_outcome()),
        attempts: vec![first_attempt()],
        queued_group: Some("billing".parse().unwrap()),
        passed_over: vec!["fallback".parse().unwrap()],
        dispatched: vec![
            DispatchedAttempt {
                attempt: attempt_number(1),
                span_id: span(0xa1),
                queued_at: Ts::UNIX_EPOCH,
                unclaimed_end: None,
            },
            DispatchedAttempt {
                attempt: attempt_number(2),
                span_id: span(0xa2),
                queued_at: Ts::UNIX_EPOCH,
                unclaimed_end: None,
            },
        ],
    }
}

pub(crate) fn record() -> CallRecord {
    CallRecord {
        init: CallRecordInit {
            call_id: CALL.to_owned(),
            op_id: OP.to_owned(),
            contract: "acme.orders.v1".to_owned(),
            revision: 4,
            content_hash: "sha256:abc".to_owned(),
            exchange_pattern:
                ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern::RequestResponse as i32,
            tenant: "acme".to_owned(),
            scope: "billing-ui".to_owned(),
            client_id: "billing-ui".to_owned(),
            user_subject: "ann".to_owned(),
            user_issuer: "https://login.acme.com".to_owned(),
            idempotency_key: "order-77".to_owned(),
            request: REQUEST_PAYLOAD.to_vec(),
            forward: FORWARD_BLOB.to_vec(),
            metadata: METADATA_BLOB.to_vec(),
            trace: Some(TraceContext {
                traceparent: "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01".to_owned(),
                tracestate: TRACESTATE.to_owned(),
                baggage: BAGGAGE.to_owned(),
            }),
            caller_node: NODE.to_owned(),
            stop_grace_ms: 5_000,
            pinned_group: "billing".to_owned(),
            first_item_carried: false,
            trace_user_attributes: Some(ostrel_proto::ostrel::internal::v1::TraceUserAttributes {
                entries: vec![ostrel_proto::ostrel::internal::v1::TraceUserAttribute {
                    name: "plan".to_owned(),
                    value: Some(
                        ostrel_proto::ostrel::internal::v1::trace_user_attribute::Value::Text(
                            USER_ATTRIBUTE.to_owned(),
                        ),
                    ),
                }],
            }),
            ..CallRecordInit::default()
        },
        forwarded_token: Some(ForwardedToken::new(Bytes::from_static(USER_TOKEN))),
        dedup: None,
        admitted_at: ts(1_800_000_000_000_000),
        deadline: ts(1_800_000_030_000_000),
        wait_until: Some(ts(1_800_000_000_500_000)),
        state: CallState::Completed,
        cancel: Some(CancelMark {
            requested_at: ts(1_800_000_002_000_000),
            reason: "customer asked".to_owned(),
            by: "olga".to_owned(),
        }),
        collect: Some(CollectRule::Quorum(std::num::NonZeroU32::new(2).unwrap())),
        branches: vec![unicast_branch()],
        decided_outcome: Some(DecidedOutcome {
            outcome: ok_outcome(),
            branches: vec![BranchResult {
                group: "billing".to_owned(),
                outcome: Some(failed_outcome()),
                payload: BRANCH_PAYLOAD.to_vec(),
            }],
        }),
        progress: Some(Progress {
            percent: Some(40),
            message: PROGRESS_MESSAGE.to_owned(),
            at: Some(ts(1_800_000_004_250_000).into()),
        }),
        outcome: Some(ok_outcome()),
        expires_at: Some(ts(1_800_086_400_000_000)),
        span_id: span(0xc0),
    }
}

fn app(
    answer: impl Fn() -> Result<Option<CallRecord>, ReadError> + Send + Sync + 'static,
) -> (Router, Queries<CallId>) {
    let (call, queries) = scripted_read(answer);
    let (check, _) = scripted_check(|| unreachable!("no check is asked"));
    let (push, _) = scripted_push(|| unreachable!("no push is asked"));
    let router = router(AdminApiState {
        source: test_support::source(1_000, &[]),
        failures: AuthFailures::default(),
        auth: Arc::new(control_auth()),
        check,
        push,
        now: Arc::new(now),
        audit: Arc::new(AuditLog::log_only(Arc::new(|| {
            Some(Ts::try_from(1_800_000_000_000_000).unwrap())
        }))),
        writes: unreachable_writes(),
        reads: AdminReads {
            call,
            ..unreachable_reads()
        },
    });
    (router, queries)
}

async fn get(app: Router, path: &str) -> (StatusCode, String) {
    let token = viewer_token();
    let mut request = Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(AUTHORIZATION, format!("Bearer {}", token.expose()))
        .body(Body::empty())
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from(([10, 0, 0, 1], 40_000))));
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

fn ok_json() -> Value {
    json!({"code": "OK", "executed": "YES", "attempts": 2})
}

fn failed_json() -> Value {
    json!({
        "code": "APP_ERROR",
        "executed": "YES",
        "appError": {"type": "card_declined", "retryable": true},
        "attempts": 1,
    })
}

fn attempt_json() -> Value {
    json!({
        "attempt": 1,
        "group": "billing",
        "regId": REG,
        "clientId": "billing-svc",
        "nodeId": NODE,
        "labels": {"zone": "a"},
        "claimedAtUnixUs": 1_800_000_001_000_000_i64,
        "leaseExpiresAtUnixUs": 1_800_000_011_000_000_i64,
        "stopping": {"reason": "operator cancel", "sinceUnixUs": 1_800_000_002_000_000_i64},
        "outcome": failed_json(),
        "endedAtUnixUs": 1_800_000_003_000_000_i64,
        "spanId": "00000000000000a1",
    })
}

fn branch_json() -> Value {
    json!({
        "state": "COMPLETED",
        "currentAttempt": 2,
        "retries": 1,
        "redeliveries": 0,
        "pendingOutcome": failed_json(),
        "outcome": ok_json(),
        "queuedGroup": "billing",
        "passedOver": ["fallback"],
        "dispatched": [
            {"attempt": 1, "spanId": "00000000000000a1"},
            {"attempt": 2, "spanId": "00000000000000a2"},
        ],
        "attempts": [attempt_json()],
    })
}

#[tokio::test]
async fn a_call_is_read_by_its_id_with_its_branches_and_attempts() {
    let (app, queries) = app(|| Ok(Some(record())));

    let (status, body) = get(app, &format!("/api/v1/calls/{CALL}")).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(queries.received(), vec![CALL.parse::<CallId>().unwrap()]);
    let mut expected = json!({
        "callId": CALL,
        "op": OP,
        "contract": "acme.orders.v1",
        "revision": 4,
        "contentHash": "sha256:abc",
        "exchangePattern": "REQUEST_RESPONSE",
        "state": "COMPLETED",
        "tenant": "acme",
        "scope": "billing-ui",
        "clientId": "billing-ui",
        "userSubject": "ann",
        "userIssuer": "https://login.acme.com",
        "idempotencyKey": "order-77",
        "traceparent": "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
        "callerNode": NODE,
        "stopGraceUs": 5_000_000_i64,
        "pinnedGroup": "billing",
        "admittedAtUnixUs": 1_800_000_000_000_000_i64,
        "deadlineUnixUs": 1_800_000_030_000_000_i64,
        "waitUntilUnixUs": 1_800_000_000_500_000_i64,
        "expiresAtUnixUs": 1_800_086_400_000_000_i64,
        "spanId": "00000000000000c0",
    });
    expected["cancel"] = json!({
        "requestedAtUnixUs": 1_800_000_002_000_000_i64,
        "reason": "customer asked",
        "by": "olga",
    });
    expected["collect"] = json!({"rule": "QUORUM", "quorum": 2});
    expected["progress"] = json!({"percent": 40, "atUnixUs": 1_800_000_004_250_000_i64});
    expected["decided"] = json!({
        "outcome": ok_json(),
        "branches": [{"group": "billing", "outcome": failed_json()}],
    });
    expected["outcome"] = ok_json();
    expected["branches"] = json!([branch_json()]);
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), expected);
}

#[tokio::test]
async fn no_token_payload_error_text_or_message_leaves_a_call_but_the_cancel_reason_the_idempotency_key_and_the_labels_do()
 {
    let (app, _queries) = app(|| Ok(Some(record())));

    let (status, body) = get(app, &format!("/api/v1/calls/{CALL}")).await;

    assert_eq!(status, StatusCode::OK);
    for planted in [
        std::str::from_utf8(USER_TOKEN).unwrap(),
        "user-token",
        std::str::from_utf8(REQUEST_PAYLOAD).unwrap(),
        std::str::from_utf8(FORWARD_BLOB).unwrap(),
        std::str::from_utf8(METADATA_BLOB).unwrap(),
        std::str::from_utf8(ERROR_PAYLOAD).unwrap(),
        ERROR_MESSAGE,
        PROGRESS_MESSAGE,
        std::str::from_utf8(BRANCH_PAYLOAD).unwrap(),
        TRACESTATE,
        BAGGAGE,
        SESSION,
        USER_ATTRIBUTE,
    ] {
        assert!(!body.contains(planted), "the answer carries `{planted}`");
    }
    let shown: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(shown["cancel"]["reason"], "customer asked");
    assert_eq!(shown["cancel"]["by"], "olga");
    assert_eq!(shown["idempotencyKey"], "order-77");
    assert_eq!(shown["branches"][0]["attempts"][0]["labels"]["zone"], "a");
    assert_eq!(
        shown["branches"][0]["attempts"][0]["stopping"]["reason"],
        "operator cancel"
    );
}

#[tokio::test]
async fn a_call_the_backend_does_not_hold_is_not_found() {
    let (app, queries) = app(|| Ok(None));

    let (status, body) = get(app, &format!("/api/v1/calls/{CALL}")).await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    let problem: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(problem["type"], "urn:ostrel:control:not-found");
    assert_eq!(problem["detail"], "no call has this id");
    assert_eq!(queries.received().len(), 1);
}

#[tokio::test]
async fn an_id_that_is_not_a_call_id_is_not_found_alike_and_asks_nothing() {
    let (app, queries) = app(|| unreachable!("a malformed id reaches no read"));

    let (status, body) = get(app, "/api/v1/calls/not-a-call").await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    let problem: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(problem["type"], "urn:ostrel:control:not-found");
    assert_eq!(problem["detail"], "no call has this id");
    assert_eq!(queries.received(), Vec::<CallId>::new());
}

#[tokio::test]
async fn a_backend_that_does_not_answer_is_unavailable_and_one_that_fails_is_internal() {
    let (unavailable, _) = app(|| {
        Err(ReadError::Unavailable(
            "the Backend did not answer".to_owned(),
        ))
    });
    let (status, body) = get(unavailable, &format!("/api/v1/calls/{CALL}")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(body.contains("the Backend did not answer"));

    let (internal, _) = app(|| Err(ReadError::Internal("the call could not be read".to_owned())));
    let (status, body) = get(internal, &format!("/api/v1/calls/{CALL}")).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(body.contains("the call could not be read"));
}

#[tokio::test]
async fn a_unicast_branch_names_no_branch_and_a_broadcast_branch_names_its_group() {
    let mut broadcast = record();
    broadcast.branches = vec![BranchRecord {
        scheduled_retries: Vec::new(),
        branch: Branch::Group("billing".parse().unwrap()),
        ..unicast_branch()
    }];
    broadcast.collect = Some(CollectRule::FirstOk);
    let (broadcast_app, _) = app(move || Ok(Some(broadcast.clone())));

    let (_, body) = get(broadcast_app, &format!("/api/v1/calls/{CALL}")).await;

    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["branches"][0]["branch"], "billing");
    assert_eq!(body["collect"], json!({"rule": "FIRST_OK"}));

    let (unicast_app, _) = app(|| Ok(Some(record())));
    let (_, body) = get(unicast_app, &format!("/api/v1/calls/{CALL}")).await;
    let body: Value = serde_json::from_str(&body).unwrap();
    assert!(body["branches"][0].get("branch").is_none());
}

#[tokio::test]
async fn a_token_that_grants_no_role_is_refused_the_call_and_nothing_is_read() {
    let (app, queries) = app(|| Ok(None));

    assert_refused_for_want_of_a_role(app, &format!("/api/v1/calls/{CALL}")).await;

    assert_eq!(queries.received(), Vec::new());
}
