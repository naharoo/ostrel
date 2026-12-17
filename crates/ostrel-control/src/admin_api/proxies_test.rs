//! Who a request to the control port comes from, and what a source that sends refused credentials is allowed.

use axum::http::{Method, StatusCode};
use serde_json::Value;

use super::test_support::{
    CapturedLog, admin_token, app_with_source, forged_token, roleless_token, send_raw, source,
    unreachable_reads, unreachable_writes, viewer_token,
};

const ME: &str = "/api/v1/me";
const PEER: [u8; 4] = [10, 0, 0, 1];

fn bearer(token: &ostrel_auth::token_issuers::BearerToken) -> String {
    format!("Bearer {}", token.expose())
}

fn app(burst: u32, networks: &[&str]) -> axum::Router {
    app_with_source(
        source(burst, networks),
        unreachable_reads(),
        unreachable_writes(),
    )
}

async fn status_of(app: &axum::Router, headers: &[(&str, &str)], peer: [u8; 4]) -> StatusCode {
    send_raw(app.clone(), Method::GET, ME, headers, peer)
        .await
        .0
}

fn denial_ips(log: &str) -> Vec<String> {
    log.lines()
        .filter(|line| line.contains("action=control.denied"))
        .map(|line| {
            let (_before, after) = line.split_once(" ip=").expect("a record names its ip");
            after.split(' ').next().unwrap().to_owned()
        })
        .collect()
}

#[tokio::test]
async fn a_refusal_is_audited_with_the_peer_when_no_proxy_is_trusted() {
    let log = CapturedLog::default();
    let _guard = log.guard();
    let forged = bearer(&forged_token());

    status_of(
        &app(100, &[]),
        &[
            ("authorization", &forged),
            ("x-forwarded-for", "203.0.113.9"),
        ],
        PEER,
    )
    .await;

    assert_eq!(denial_ips(&log.text()), ["10.0.0.1"]);
}

#[tokio::test]
async fn a_refusal_is_audited_with_the_client_a_trusted_proxy_names() {
    let log = CapturedLog::default();
    let _guard = log.guard();
    let forged = bearer(&forged_token());

    status_of(
        &app(100, &["10.0.0.0/8"]),
        &[
            ("authorization", &forged),
            ("x-forwarded-for", "203.0.113.9"),
        ],
        PEER,
    )
    .await;

    assert_eq!(denial_ips(&log.text()), ["203.0.113.9"]);
}

#[tokio::test]
async fn a_refusal_for_want_of_a_role_is_audited_with_the_same_source() {
    let log = CapturedLog::default();
    let _guard = log.guard();
    let viewer = bearer(&viewer_token());

    let (status, _headers, _body) = send_raw(
        app(100, &["10.0.0.0/8"]),
        Method::GET,
        "/api/v1/config",
        &[
            ("authorization", &viewer),
            ("x-forwarded-for", "203.0.113.9"),
        ],
        PEER,
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(denial_ips(&log.text()), ["203.0.113.9"]);
}

#[tokio::test]
async fn a_source_may_send_its_burst_of_refused_tokens_and_is_told_to_wait_for_the_next() {
    let app = app(2, &[]);
    let forged = bearer(&forged_token());
    let headers = [("authorization", forged.as_str())];

    let first = status_of(&app, &headers, PEER).await;
    let second = status_of(&app, &headers, PEER).await;
    let (third, answered, body) = send_raw(app.clone(), Method::GET, ME, &headers, PEER).await;

    assert_eq!(
        [first, second, third],
        [
            StatusCode::UNAUTHORIZED,
            StatusCode::UNAUTHORIZED,
            StatusCode::TOO_MANY_REQUESTS
        ]
    );
    assert_eq!(answered.get("retry-after").unwrap(), "1");
    assert_eq!(
        answered.get("content-type").unwrap(),
        "application/problem+json"
    );
    let problem: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(problem["type"], "urn:ostrel:control:rate-limited");
    assert_eq!(problem["status"], 429);
    assert_eq!(
        problem["detail"],
        "too many refused credentials came from this source; retry after 1 s"
    );
}

#[tokio::test]
async fn a_source_that_is_limited_is_still_served_when_its_token_is_valid() {
    let app = app(1, &[]);
    let forged = bearer(&forged_token());
    status_of(&app, &[("authorization", &forged)], PEER).await;
    assert_eq!(
        status_of(&app, &[("authorization", &forged)], PEER).await,
        StatusCode::TOO_MANY_REQUESTS
    );

    let admin = bearer(&admin_token());

    assert_eq!(
        status_of(&app, &[("authorization", &admin)], PEER).await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_request_with_no_credential_costs_the_source_nothing() {
    let app = app(1, &[]);
    for _ in 0..5 {
        assert_eq!(status_of(&app, &[], PEER).await, StatusCode::UNAUTHORIZED);
    }
    let forged = bearer(&forged_token());

    assert_eq!(
        status_of(&app, &[("authorization", &forged)], PEER).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn an_authorization_header_that_is_not_a_bearer_token_is_a_refused_credential() {
    let app = app(1, &[]);
    let basic = [("authorization", "Basic dXNlcjpwYXNz")];

    assert_eq!(
        status_of(&app, &basic, PEER).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        status_of(&app, &basic, PEER).await,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn a_valid_token_that_grants_no_role_or_too_little_costs_the_source_nothing() {
    let app = app(1, &[]);
    let roleless = bearer(&roleless_token());
    let viewer = bearer(&viewer_token());
    for _ in 0..4 {
        assert_eq!(
            status_of(&app, &[("authorization", &roleless)], PEER).await,
            StatusCode::FORBIDDEN
        );
        let (status, _headers, _body) = send_raw(
            app.clone(),
            Method::GET,
            "/api/v1/config",
            &[("authorization", &viewer)],
            PEER,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let forged = bearer(&forged_token());

    assert_eq!(
        status_of(&app, &[("authorization", &forged)], PEER).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn the_limit_is_of_the_client_a_trusted_proxy_names_so_one_client_does_not_limit_another() {
    let app = app(1, &["10.0.0.0/8"]);
    let forged = bearer(&forged_token());
    let by = |client: &'static str| {
        [
            ("authorization", forged.as_str()),
            ("x-forwarded-for", client),
        ]
    };

    assert_eq!(
        status_of(&app, &by("203.0.113.9"), PEER).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        status_of(&app, &by("203.0.113.9"), PEER).await,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        status_of(&app, &by("203.0.113.10"), PEER).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn behind_no_trusted_proxy_a_forged_header_does_not_spread_the_refusals_over_other_sources() {
    let app = app(1, &[]);
    let forged = bearer(&forged_token());
    let by = |client: &'static str| {
        [
            ("authorization", forged.as_str()),
            ("x-forwarded-for", client),
        ]
    };

    assert_eq!(
        status_of(&app, &by("203.0.113.9"), PEER).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        status_of(&app, &by("203.0.113.10"), PEER).await,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn a_request_that_is_limited_is_audited_as_denied_and_says_why() {
    let log = CapturedLog::default();
    let guard = log.guard();
    let app = app(1, &[]);
    let forged = bearer(&forged_token());
    status_of(&app, &[("authorization", &forged)], PEER).await;

    status_of(&app, &[("authorization", &forged)], PEER).await;

    drop(guard);
    let limited: Vec<String> = log
        .text()
        .lines()
        .filter(|line| line.contains("too many refused credentials"))
        .map(str::to_owned)
        .collect();
    assert_eq!(limited.len(), 1, "{}", log.text());
    for expected in [
        "action=control.denied",
        "outcome=denied",
        "surface=admin_api",
        "ip=10.0.0.1",
    ] {
        assert!(limited[0].contains(expected), "{expected}: {}", limited[0]);
    }
}
