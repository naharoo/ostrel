use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, WWW_AUTHENTICATE};
use axum::http::{HeaderMap, HeaderValue, Method, Request, StatusCode};
use bytes::Bytes;
use ostrel_core::auth_failures::{AuthFailureReason, AuthFailures, AuthSurface};
use ostrel_registry::pipeline::{
    ControlRole, LinkError, OwnershipError, PipelineError, PushMode, Seq,
};
use ostrel_values::Ts;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::*;
use crate::admin_api::request::MAX_BODY_BYTES;
use crate::admin_api::test_support::{
    CONTENT_HASH, CapturedLog, admin_token, check_report, control_auth, foreign_issuer_token,
    forged_token, now, push_report, roleless_token, scripted_check, scripted_push,
    unreachable_reads, unreachable_writes, viewer_token,
};

const CHECK_PATH: &str = "/api/v1/contracts:check";
const PUSH_PATH: &str = "/api/v1/contracts:push";
const PACKAGE: &str = "acme.orders.v1";

/// A body that fails while it is read.
struct FailingBody;

impl futures_core::Stream for FailingBody {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(Some(Err(std::io::Error::other("the body broke"))))
    }
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: Value,
}

fn app(check: ContractCheck, push: ContractPush) -> Router {
    app_counting(check, push, &AuthFailures::default())
}

fn app_counting(check: ContractCheck, push: ContractPush, failures: &AuthFailures) -> Router {
    app_limited(check, push, failures, 1_000)
}

/// An app whose client source may send `burst` refusals before it is limited.
fn app_limited(
    check: ContractCheck,
    push: ContractPush,
    failures: &AuthFailures,
    burst: u32,
) -> Router {
    router(AdminApiState {
        source: test_support::source(burst, &[]),
        failures: failures.clone(),
        auth: Arc::new(control_auth()),
        check,
        push,
        now: Arc::new(now),
        audit: Arc::new(AuditLog::log_only(Arc::new(|| {
            Some(Ts::try_from(1_800_000_000_000_000).unwrap())
        }))),
        writes: unreachable_writes(),
        reads: AdminReads {
            ..unreachable_reads()
        },
    })
}

fn json_body() -> String {
    r#"{"package":"acme.orders.v1","descriptor_set":"AQID"}"#.to_owned()
}

fn forced_json_body() -> String {
    r#"{"package":"acme.orders.v1","descriptor_set":"AQID","force":true}"#.to_owned()
}

fn post(path: &str, body: &str) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_owned()))
        .unwrap()
}

fn authorized(path: &str, body: &str, token: &str) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri(path)
        .header(CONTENT_TYPE, "application/json")
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(body.to_owned()))
        .unwrap()
}

fn multipart(parts: &[(&str, &[u8])]) -> (String, Vec<u8>) {
    let boundary = "ostrel-boundary";
    let mut body = Vec::new();
    for (name, value) in parts {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(value);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

async fn send(app: Router, request: Request<Body>) -> Answer {
    let mut request = request;
    request.extensions_mut().insert(ConnectInfo(SocketAddr::new(
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
        40_000,
    )));
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    Answer {
        status,
        headers,
        body: serde_json::from_slice(&body).unwrap(),
    }
}

#[tokio::test]
async fn a_check_without_a_bearer_token_is_unauthorized() {
    let (check, calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));

    let answer = send(app(check, push), post(CHECK_PATH, &json_body())).await;

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.headers.get(WWW_AUTHENTICATE).unwrap(), "Bearer");
    assert_eq!(
        answer.headers.get(CONTENT_TYPE).unwrap(),
        "application/problem+json"
    );
    assert_eq!(answer.body["type"], "urn:ostrel:control:unauthorized");
    assert_eq!(answer.body["title"], "Unauthorized");
    assert_eq!(answer.body["status"], 401);
    assert_eq!(answer.body["ok"], false);
    assert_eq!(answer.body["detail"], "the request has no bearer token");
    assert_eq!(calls.calls().len(), 0);
}

#[tokio::test]
async fn a_check_with_a_bearer_token_that_does_not_verify_is_unauthorized() {
    let (check, calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));
    let token = forged_token();

    let answer = send(
        app(check, push),
        authorized(CHECK_PATH, &json_body(), token.expose()),
    )
    .await;

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.headers.get(WWW_AUTHENTICATE).unwrap(), "Bearer");
    assert_eq!(answer.body["type"], "urn:ostrel:control:unauthorized");
    assert_eq!(answer.body["detail"], "the bearer token is not valid");
    assert_eq!(calls.calls().len(), 0);
}

/// The 401 of a refused credential says the same thing whatever refused it: a caller that cannot authenticate
/// must not learn which issuers the port trusts, which attributes it requires, or whether a token merely expired.
#[tokio::test]
async fn an_invalid_bearer_token_is_refused_without_naming_what_refused_it() {
    for token in [forged_token(), foreign_issuer_token()] {
        let (check, calls) = scripted_check(|| Ok(check_report()));
        let (push, _push_calls) = scripted_push(|| Ok(push_report()));

        let answer = send(
            app(check, push),
            authorized(CHECK_PATH, &json_body(), token.expose()),
        )
        .await;

        assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
        assert_eq!(answer.headers.get(WWW_AUTHENTICATE).unwrap(), "Bearer");
        assert_eq!(answer.body["detail"], "the bearer token is not valid");
        assert_eq!(calls.calls().len(), 0);
    }
}

#[tokio::test]
async fn an_invalid_bearer_token_is_audited_as_denied_with_the_cause_the_answer_withholds() {
    let (check, _calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));
    let token = foreign_issuer_token();
    let log = CapturedLog::default();

    let answer = {
        let _guard = log.guard();
        send(
            app(check, push),
            authorized(CHECK_PATH, &json_body(), token.expose()),
        )
        .await
    };

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    let audited = log.text();
    assert!(audited.contains("action=control.denied"), "{audited}");
    assert!(audited.contains("outcome=denied"), "{audited}");
    assert!(
        audited.contains(r#"no token issuer trusts issuer "https://login.other.example""#),
        "{audited}"
    );
    assert!(audited.contains("subject= "), "{audited}");
    assert!(audited.contains("ip=10.0.0.1"), "{audited}");
}

#[tokio::test]
async fn a_check_reports_the_contract_it_checked() {
    let (check, calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));
    let token = viewer_token();

    let answer = send(
        app(check, push),
        authorized(CHECK_PATH, &json_body(), token.expose()),
    )
    .await;

    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(
        answer.body,
        json!({
            "ok": true,
            "content_hash": CONTENT_HASH,
            "errors": [],
            "warnings": [],
            "diff_summary": "first revision",
        })
    );
    let recorded = calls.calls();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].0.role, Some(ControlRole::Viewer));
    assert_eq!(recorded[0].1.package, PACKAGE);
    assert_eq!(recorded[0].1.mode, PushMode::Normal);
}

#[tokio::test]
async fn a_check_the_ownership_rule_denies_is_forbidden() {
    let (check, _calls) = scripted_check(|| {
        Err(PipelineError::Ownership(OwnershipError::NotOwner {
            package: PACKAGE.to_owned(),
            prefix: "acme.".to_owned(),
        }))
    });
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));
    let token = viewer_token();
    let log = CapturedLog::default();

    let answer = {
        let _guard = log.guard();
        send(
            app(check, push),
            authorized(CHECK_PATH, &json_body(), token.expose()),
        )
        .await
    };

    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(
        answer.body["errors"],
        json!([{
            "path": PACKAGE,
            "code": "NOT_OWNER",
            "message": "the registry.ownership rule of prefix `acme.` does not allow pushing acme.orders.v1",
        }])
    );
    assert!(log.text().contains("action=contract.ownership_denied"));
}

#[tokio::test]
async fn a_push_of_a_contract_the_registry_rejects_is_unprocessable() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| {
        Err(PipelineError::Link(LinkError::PackageNotInSet {
            package: PACKAGE.to_owned(),
        }))
    });
    let token = viewer_token();

    let answer = send(
        app(check, push),
        authorized(PUSH_PATH, &json_body(), token.expose()),
    )
    .await;

    assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(answer.body["type"], "urn:ostrel:control:contract-rejected");
    assert_eq!(answer.body["ok"], false);
    assert_eq!(
        answer.body["detail"],
        "parse and link: no file of the descriptor set has package acme.orders.v1"
    );
    assert_eq!(
        answer.body["errors"],
        json!([{
            "path": PACKAGE,
            "code": "PACKAGE_NOT_IN_SET",
            "message": "no file of the descriptor set has package acme.orders.v1",
        }])
    );
    assert_eq!(answer.body["warnings"], json!([]));
}

#[tokio::test]
async fn a_push_that_conflicts_is_a_conflict() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| {
        Err(PipelineError::Conflict {
            current: Seq::from(7),
        })
    });
    let token = admin_token();

    let answer = send(
        app(check, push),
        authorized(PUSH_PATH, &json_body(), token.expose()),
    )
    .await;

    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert_eq!(answer.body["type"], "urn:ostrel:control:conflict");
    assert_eq!(
        answer.body["errors"],
        json!([{
            "path": PACKAGE,
            "code": "PUSH_CONFLICT",
            "message": "another push changed the contracts twice while this one ran (change sequence 7); push again",
        }])
    );
}

#[tokio::test]
async fn a_push_reports_the_revision_it_wrote() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, calls) = scripted_push(|| Ok(push_report()));
    let token = admin_token();
    let log = CapturedLog::default();

    let answer = {
        let _guard = log.guard();
        send(
            app(check, push),
            authorized(PUSH_PATH, &json_body(), token.expose()),
        )
        .await
    };

    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(
        answer.body,
        json!({
            "ok": true,
            "revision": 3,
            "content_hash": CONTENT_HASH,
            "errors": [],
            "warnings": [],
            "diff_summary": "first revision",
        })
    );
    assert!(log.text().contains("action=contract.pushed"));
    assert!(log.text().contains("subject=root"));
    let recorded = calls.calls();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].0.role, Some(ControlRole::Admin));
}

#[tokio::test]
async fn a_forced_push_is_audited_as_forced_and_asked_of_the_pipeline() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, calls) = scripted_push(|| Ok(push_report()));
    let token = admin_token();
    let log = CapturedLog::default();

    let answer = {
        let _guard = log.guard();
        send(
            app(check, push),
            authorized(PUSH_PATH, &forced_json_body(), token.expose()),
        )
        .await
    };

    assert_eq!(answer.status, StatusCode::OK);
    assert!(log.text().contains("action=contract.pushed_forced"));
    let recorded = calls.calls();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].1.mode, PushMode::Force);
}

#[tokio::test]
async fn a_push_with_a_multipart_body_is_accepted() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, calls) = scripted_push(|| Ok(push_report()));
    let token = admin_token();
    let (content_type, body) = multipart(&[
        ("package", PACKAGE.as_bytes()),
        ("descriptor_set", &[1, 2, 3]),
    ]);
    let request = Request::builder()
        .method(Method::POST)
        .uri(PUSH_PATH)
        .header(CONTENT_TYPE, content_type)
        .header(AUTHORIZATION, format!("Bearer {}", token.expose()))
        .body(Body::from(body))
        .unwrap();

    let answer = send(app(check, push), request).await;

    assert_eq!(answer.status, StatusCode::OK);
    let recorded = calls.calls();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].1.package, PACKAGE);
    assert_eq!(recorded[0].1.descriptor_set.as_ref(), &[1, 2, 3]);
}

#[tokio::test]
async fn a_push_with_a_content_type_the_admin_api_does_not_read_is_refused() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));
    let token = admin_token();
    let request = Request::builder()
        .method(Method::POST)
        .uri(PUSH_PATH)
        .header(CONTENT_TYPE, "text/plain")
        .header(AUTHORIZATION, format!("Bearer {}", token.expose()))
        .body(Body::from("acme.orders.v1"))
        .unwrap();

    let answer = send(app(check, push), request).await;

    assert_eq!(answer.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(
        answer.body["type"],
        "urn:ostrel:control:unsupported-media-type"
    );
}

#[tokio::test]
async fn a_push_with_a_body_that_is_not_json_is_refused() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));
    let token = admin_token();

    let answer = send(
        app(check, push),
        authorized(PUSH_PATH, "not json", token.expose()),
    )
    .await;

    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.body["type"], "urn:ostrel:control:bad-request");
}

#[tokio::test]
async fn an_unknown_path_is_not_found() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));

    let answer = send(
        app(check, push),
        post("/api/v1/no-such-route", &json_body()),
    )
    .await;

    assert_eq!(answer.status, StatusCode::NOT_FOUND);
    assert_eq!(answer.body["type"], "urn:ostrel:control:not-found");
    assert_eq!(
        answer.headers.get(CONTENT_TYPE).unwrap(),
        "application/problem+json"
    );
}

#[tokio::test]
async fn a_contract_path_with_another_method_is_not_allowed() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));
    let request = Request::builder()
        .method(Method::GET)
        .uri(CHECK_PATH)
        .body(Body::empty())
        .unwrap();

    let answer = send(app(check, push), request).await;

    assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(answer.body["type"], "urn:ostrel:control:method-not-allowed");
}

#[tokio::test]
async fn the_contracts_listing_is_read_with_get_and_a_post_of_it_is_not_allowed() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));

    let answer = send(app(check, push), post("/api/v1/contracts", &json_body())).await;

    assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(answer.body["type"], "urn:ostrel:control:method-not-allowed");
}

#[tokio::test]
async fn a_check_with_an_authorization_header_that_is_not_text_is_unauthorized() {
    let (check, calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));
    let request = Request::builder()
        .method(Method::POST)
        .uri(CHECK_PATH)
        .header(CONTENT_TYPE, "application/json")
        .header(AUTHORIZATION, HeaderValue::from_bytes(&[0xff]).unwrap())
        .body(Body::from(json_body()))
        .unwrap();

    let answer = send(app(check, push), request).await;

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        answer.body["detail"],
        "the Authorization header is not text"
    );
    assert_eq!(calls.calls().len(), 0);
}

#[tokio::test]
async fn a_check_with_an_authorization_header_without_a_token_is_unauthorized() {
    let (check, calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));
    let request = Request::builder()
        .method(Method::POST)
        .uri(CHECK_PATH)
        .header(CONTENT_TYPE, "application/json")
        .header(AUTHORIZATION, "Bearer")
        .body(Body::from(json_body()))
        .unwrap();

    let answer = send(app(check, push), request).await;

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        answer.body["detail"],
        "the Authorization header carries no bearer token"
    );
    assert_eq!(calls.calls().len(), 0);
}

#[tokio::test]
async fn a_check_with_another_authorization_scheme_is_unauthorized() {
    let (check, calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));
    let request = Request::builder()
        .method(Method::POST)
        .uri(CHECK_PATH)
        .header(CONTENT_TYPE, "application/json")
        .header(AUTHORIZATION, "Basic dXNlcjpwYXNz")
        .body(Body::from(json_body()))
        .unwrap();

    let answer = send(app(check, push), request).await;

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        answer.body["detail"],
        "the Authorization header does not carry a bearer token"
    );
    assert_eq!(calls.calls().len(), 0);
}

#[tokio::test]
async fn a_check_with_an_empty_bearer_token_is_unauthorized() {
    let (check, calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));
    let request = Request::builder()
        .method(Method::POST)
        .uri(CHECK_PATH)
        .header(CONTENT_TYPE, "application/json")
        .header(AUTHORIZATION, "Bearer ")
        .body(Body::from(json_body()))
        .unwrap();

    let answer = send(app(check, push), request).await;

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        answer.body["detail"],
        "the Authorization header carries no bearer token"
    );
    assert_eq!(calls.calls().len(), 0);
}

#[tokio::test]
async fn a_push_with_a_body_larger_than_the_limit_is_refused() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, calls) = scripted_push(|| Ok(push_report()));
    let token = admin_token();
    let request = Request::builder()
        .method(Method::POST)
        .uri(PUSH_PATH)
        .header(CONTENT_TYPE, "application/json")
        .header(CONTENT_LENGTH, (MAX_BODY_BYTES + 1).to_string())
        .header(AUTHORIZATION, format!("Bearer {}", token.expose()))
        .body(Body::from(json_body()))
        .unwrap();

    let answer = send(app(check, push), request).await;

    assert_eq!(answer.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(answer.body["type"], "urn:ostrel:control:payload-too-large");
    assert_eq!(calls.calls().len(), 0);
}

#[tokio::test]
async fn a_push_with_a_multipart_body_larger_than_the_limit_is_refused() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, calls) = scripted_push(|| Ok(push_report()));
    let token = admin_token();
    let descriptor_set = vec![0_u8; MAX_BODY_BYTES + 1];
    let (content_type, body) = multipart(&[
        ("package", PACKAGE.as_bytes()),
        ("descriptor_set", &descriptor_set),
    ]);
    let request = Request::builder()
        .method(Method::POST)
        .uri(PUSH_PATH)
        .header(CONTENT_TYPE, content_type)
        .header(AUTHORIZATION, format!("Bearer {}", token.expose()))
        .body(Body::from(body))
        .unwrap();

    let answer = send(app(check, push), request).await;

    assert_eq!(answer.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(calls.calls().len(), 0);
}

#[tokio::test]
async fn a_push_with_a_multipart_body_whose_part_breaks_is_refused() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, calls) = scripted_push(|| Ok(push_report()));
    let token = admin_token();
    let body = "--ostrel-boundary\r\nContent-Disposition: form-data; name=\"package\"\r\n\r\nacme.orders.v1";
    let request = Request::builder()
        .method(Method::POST)
        .uri(PUSH_PATH)
        .header(
            CONTENT_TYPE,
            "multipart/form-data; boundary=ostrel-boundary",
        )
        .header(AUTHORIZATION, format!("Bearer {}", token.expose()))
        .body(Body::from(body.to_owned()))
        .unwrap();

    let answer = send(app(check, push), request).await;

    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.body["type"], "urn:ostrel:control:bad-request");
    assert_eq!(calls.calls().len(), 0);
}

#[tokio::test]
async fn a_push_with_a_multipart_body_without_a_boundary_is_refused() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, calls) = scripted_push(|| Ok(push_report()));
    let token = admin_token();
    let request = Request::builder()
        .method(Method::POST)
        .uri(PUSH_PATH)
        .header(CONTENT_TYPE, "multipart/form-data")
        .header(AUTHORIZATION, format!("Bearer {}", token.expose()))
        .body(Body::from("--ostrel-boundary--\r\n"))
        .unwrap();

    let answer = send(app(check, push), request).await;

    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(calls.calls().len(), 0);
}

#[tokio::test]
async fn a_push_with_a_body_that_cannot_be_read_is_refused() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, calls) = scripted_push(|| Ok(push_report()));
    let token = admin_token();
    let request = Request::builder()
        .method(Method::POST)
        .uri(PUSH_PATH)
        .header(CONTENT_TYPE, "application/json")
        .header(AUTHORIZATION, format!("Bearer {}", token.expose()))
        .body(Body::from_stream(FailingBody))
        .unwrap();

    let answer = send(app(check, push), request).await;

    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.body["detail"], "the request body could not be read");
    assert_eq!(calls.calls().len(), 0);
}

#[tokio::test]
async fn a_push_with_a_content_length_that_is_not_text_is_read_without_one() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, calls) = scripted_push(|| Ok(push_report()));
    let token = admin_token();
    let request = Request::builder()
        .method(Method::POST)
        .uri(PUSH_PATH)
        .header(CONTENT_TYPE, "application/json")
        .header(CONTENT_LENGTH, HeaderValue::from_bytes(&[0xff]).unwrap())
        .header(AUTHORIZATION, format!("Bearer {}", token.expose()))
        .body(Body::from(json_body()))
        .unwrap();

    let answer = send(app(check, push), request).await;

    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(calls.calls().len(), 1);
}

#[tokio::test]
async fn an_authorization_header_that_carries_no_bearer_token_is_audited_as_a_control_denial() {
    let variants: [(Option<HeaderValue>, &str); 5] = [
        (None, "the request has no bearer token"),
        (
            Some(HeaderValue::from_bytes(&[0xff]).unwrap()),
            "the Authorization header is not text",
        ),
        (
            Some(HeaderValue::from_static("Bearer")),
            "the Authorization header carries no bearer token",
        ),
        (
            Some(HeaderValue::from_static("Basic dXNlcjpwYXNz")),
            "the Authorization header does not carry a bearer token",
        ),
        (
            Some(HeaderValue::from_static("Bearer    ")),
            "the Authorization header carries no bearer token",
        ),
    ];
    for (header, detail) in variants {
        let (check, calls) = scripted_check(|| Ok(check_report()));
        let (push, _push_calls) = scripted_push(|| Ok(push_report()));
        let mut request = Request::builder()
            .method(Method::POST)
            .uri(CHECK_PATH)
            .header(CONTENT_TYPE, "application/json");
        if let Some(header) = header {
            request = request.header(AUTHORIZATION, header);
        }
        let request = request.body(Body::from(json_body())).unwrap();
        let log = CapturedLog::default();

        let answer = {
            let _guard = log.guard();
            send(app(check, push), request).await
        };

        assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{detail}");
        let audited = log.text();
        assert!(
            audited.contains(&format!(
                "surface=admin_api subject= client_id= ip=10.0.0.1 action=control.denied target= \
                 outcome=denied trace_id= span_id= details=detail={detail}\n"
            )),
            "{detail}: {audited}"
        );
        assert!(
            !audited.contains("dXNlcjpwYXNz"),
            "the content of the header is not recorded: {audited}"
        );
        assert_eq!(calls.calls().len(), 0);
    }
}

fn refused_by_control(failures: &AuthFailures, reason: AuthFailureReason) -> u64 {
    failures.total(AuthSurface::Control, reason)
}

fn nothing_else_counted(failures: &AuthFailures, counted: &[AuthFailureReason]) {
    for reason in AuthFailureReason::ALL {
        if !counted.contains(&reason) {
            assert_eq!(refused_by_control(failures, reason), 0, "{reason:?}");
        }
    }
}

#[tokio::test]
async fn each_token_the_control_port_cannot_read_or_verify_is_counted_once_under_its_reason() {
    let failures = AuthFailures::default();
    let tokens = [
        (None, AuthFailureReason::Missing),
        (Some("Basic abc".to_owned()), AuthFailureReason::Malformed),
        (Some("Bearer ".to_owned()), AuthFailureReason::Malformed),
        (
            Some(format!("Bearer {}", forged_token().expose())),
            AuthFailureReason::Invalid,
        ),
        (
            Some(format!("Bearer {}", foreign_issuer_token().expose())),
            AuthFailureReason::UnknownIssuer,
        ),
    ];
    let mut expected = std::collections::BTreeMap::new();
    for (authorization, reason) in tokens {
        let (check, _calls) = scripted_check(|| Ok(check_report()));
        let (push, _push_calls) = scripted_push(|| Ok(push_report()));
        let mut request = post(CHECK_PATH, &json_body());
        if let Some(authorization) = authorization {
            request.headers_mut().insert(
                AUTHORIZATION,
                HeaderValue::from_str(&authorization).unwrap(),
            );
        }

        let answer = send(app_counting(check, push, &failures), request).await;

        assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
        *expected.entry(reason.label()).or_insert(0_u64) += 1;
        assert_eq!(
            refused_by_control(&failures, reason),
            expected[reason.label()],
            "{reason:?}"
        );
    }
    nothing_else_counted(
        &failures,
        &[
            AuthFailureReason::Missing,
            AuthFailureReason::Malformed,
            AuthFailureReason::Invalid,
            AuthFailureReason::UnknownIssuer,
        ],
    );
}

#[tokio::test]
async fn a_valid_token_without_a_role_and_a_valid_token_count_no_failure() {
    let failures = AuthFailures::default();
    let (check, _calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));
    let roleless = send(
        app_counting(check, push, &failures),
        get(ME_PATH, roleless_token().expose()),
    )
    .await;
    let (check, _calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));
    let served = send(
        app_counting(check, push, &failures),
        authorized(CHECK_PATH, &json_body(), admin_token().expose()),
    )
    .await;

    assert_eq!(roleless.status, StatusCode::FORBIDDEN);
    assert_eq!(served.status, StatusCode::OK);
    nothing_else_counted(&failures, &[]);
}

#[tokio::test]
async fn a_token_without_a_role_refused_by_ownership_counts_no_failure_and_spends_no_refusal_of_its_source()
 {
    let failures = AuthFailures::default();
    let token = roleless_token();
    let (check, calls) = scripted_check(|| Err(not_owner()));
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));
    let app = app_limited(check, push, &failures, 1);
    for attempt in 1..=3 {
        let answer = send(
            app.clone(),
            authorized(CHECK_PATH, &json_body(), token.expose()),
        )
        .await;

        assert_eq!(answer.status, StatusCode::FORBIDDEN, "attempt {attempt}");
        assert_eq!(
            answer.body["errors"],
            not_owner_errors(),
            "attempt {attempt}"
        );
    }
    assert_eq!(calls.calls().len(), 3);
    nothing_else_counted(&failures, &[]);
}

fn get(path: &str, token: &str) -> Request<Body> {
    Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

fn not_owner() -> PipelineError {
    PipelineError::Ownership(OwnershipError::NotOwner {
        package: PACKAGE.to_owned(),
        prefix: "acme.".to_owned(),
    })
}

fn not_owner_errors() -> Value {
    json!([{
        "path": PACKAGE,
        "code": "NOT_OWNER",
        "message": "the registry.ownership rule of prefix `acme.` does not allow pushing acme.orders.v1",
    }])
}

#[tokio::test]
async fn a_check_of_a_token_that_grants_no_role_is_decided_by_the_pipeline() {
    let (check, calls) = scripted_check(|| Ok(check_report()));
    let (push, _push_calls) = scripted_push(|| Ok(push_report()));
    let token = roleless_token();

    let answer = send(
        app(check, push),
        authorized(CHECK_PATH, &json_body(), token.expose()),
    )
    .await;

    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(
        answer.body,
        json!({
            "ok": true,
            "content_hash": CONTENT_HASH,
            "errors": [],
            "warnings": [],
            "diff_summary": "first revision",
        })
    );
    let recorded = calls.calls();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].0.subject, "sam");
    assert_eq!(recorded[0].1.package, PACKAGE);
    assert_eq!(recorded[0].1.mode, PushMode::Normal);
}

#[tokio::test]
async fn a_push_of_a_token_that_grants_no_role_is_decided_by_the_pipeline() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, calls) = scripted_push(|| Ok(push_report()));
    let token = roleless_token();
    let log = CapturedLog::default();

    let answer = {
        let _guard = log.guard();
        send(
            app(check, push),
            authorized(PUSH_PATH, &json_body(), token.expose()),
        )
        .await
    };

    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(
        answer.body,
        json!({
            "ok": true,
            "revision": 3,
            "content_hash": CONTENT_HASH,
            "errors": [],
            "warnings": [],
            "diff_summary": "first revision",
        })
    );
    assert!(log.text().contains("action=contract.pushed"));
    assert!(log.text().contains("subject=sam"));
    let recorded = calls.calls();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].0.subject, "sam");
    assert_eq!(recorded[0].1.mode, PushMode::Normal);
}

#[tokio::test]
async fn a_check_the_ownership_rule_denies_is_refused_the_same_for_a_token_with_and_without_a_role()
{
    for (token, subject) in [(viewer_token(), "ann"), (roleless_token(), "sam")] {
        let (check, calls) = scripted_check(|| Err(not_owner()));
        let (push, _push_calls) = scripted_push(|| Ok(push_report()));
        let log = CapturedLog::default();

        let answer = {
            let _guard = log.guard();
            send(
                app(check, push),
                authorized(CHECK_PATH, &json_body(), token.expose()),
            )
            .await
        };

        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{subject}");
        assert_eq!(
            answer.body["type"], "urn:ostrel:control:forbidden",
            "{subject}"
        );
        assert_eq!(answer.body["status"], 403, "{subject}");
        assert_eq!(answer.body["errors"], not_owner_errors(), "{subject}");
        assert!(
            log.text().contains("action=contract.ownership_denied"),
            "{subject}"
        );
        assert!(
            log.text().contains(&format!("subject={subject}")),
            "{subject}"
        );
        assert_eq!(calls.calls().len(), 1, "{subject}");
    }
}

#[tokio::test]
async fn a_push_the_ownership_rule_denies_is_refused_the_same_for_a_token_with_and_without_a_role()
{
    for (token, subject) in [(viewer_token(), "ann"), (roleless_token(), "sam")] {
        let (check, _check_calls) = scripted_check(|| Ok(check_report()));
        let (push, calls) = scripted_push(|| Err(not_owner()));
        let log = CapturedLog::default();

        let answer = {
            let _guard = log.guard();
            send(
                app(check, push),
                authorized(PUSH_PATH, &json_body(), token.expose()),
            )
            .await
        };

        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{subject}");
        assert_eq!(
            answer.body["type"], "urn:ostrel:control:forbidden",
            "{subject}"
        );
        assert_eq!(answer.body["status"], 403, "{subject}");
        assert_eq!(answer.body["errors"], not_owner_errors(), "{subject}");
        assert!(
            log.text().contains("action=contract.ownership_denied"),
            "{subject}"
        );
        assert!(
            log.text().contains(&format!("subject={subject}")),
            "{subject}"
        );
        assert_eq!(calls.calls().len(), 1, "{subject}");
    }
}

#[tokio::test]
async fn a_forced_push_of_a_token_that_grants_no_role_is_asked_of_the_pipeline_and_refused_for_admins_only()
 {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, calls) = scripted_push(|| {
        Err(PipelineError::Ownership(
            OwnershipError::ForceRequiresAdmin {
                subject: "sam".to_owned(),
            },
        ))
    });
    let token = roleless_token();
    let log = CapturedLog::default();

    let answer = {
        let _guard = log.guard();
        send(
            app(check, push),
            authorized(PUSH_PATH, &forced_json_body(), token.expose()),
        )
        .await
    };

    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(answer.body["type"], "urn:ostrel:control:forbidden");
    assert_eq!(answer.body["status"], 403);
    let audited = log.text();
    assert!(
        audited.contains("action=contract.ownership_denied"),
        "{audited}"
    );
    assert!(audited.contains("subject=sam"), "{audited}");
    assert!(audited.contains("target=acme.orders.v1"), "{audited}");
    assert_eq!(
        answer.body["errors"],
        json!([{
            "path": PACKAGE,
            "code": "FORCE_REQUIRES_ADMIN",
            "message": "sam is not an admin, and only an admin may force a push",
        }])
    );
    let recorded = calls.calls();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].1.mode, PushMode::Force);
}

#[tokio::test]
async fn a_push_without_a_bearer_token_is_unauthorized() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, calls) = scripted_push(|| Ok(push_report()));

    let answer = send(app(check, push), post(PUSH_PATH, &json_body())).await;

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.headers.get(WWW_AUTHENTICATE).unwrap(), "Bearer");
    assert_eq!(answer.body["type"], "urn:ostrel:control:unauthorized");
    assert_eq!(answer.body["detail"], "the request has no bearer token");
    assert_eq!(calls.calls().len(), 0);
}

#[tokio::test]
async fn a_push_with_a_forged_bearer_token_is_unauthorized() {
    let (check, _check_calls) = scripted_check(|| Ok(check_report()));
    let (push, calls) = scripted_push(|| Ok(push_report()));
    let token = forged_token();

    let answer = send(
        app(check, push),
        authorized(PUSH_PATH, &json_body(), token.expose()),
    )
    .await;

    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.body["type"], "urn:ostrel:control:unauthorized");
    assert_eq!(calls.calls().len(), 0);
}

#[tokio::test]
async fn a_token_that_grants_no_role_is_still_forbidden_on_a_route_that_declares_a_role() {
    let (check, check_calls) = scripted_check(|| Ok(check_report()));
    let (push, push_calls) = scripted_push(|| Ok(push_report()));
    let token = roleless_token();
    let log = CapturedLog::default();

    let answer = {
        let _guard = log.guard();
        send(app(check, push), get(ME_PATH, token.expose())).await
    };

    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(answer.body["type"], "urn:ostrel:control:forbidden");
    assert_eq!(
        answer.body["detail"],
        "the bearer token grants no control role"
    );
    assert!(log.text().contains("action=control.denied"));
    assert_eq!(check_calls.calls().len() + push_calls.calls().len(), 0);
}
