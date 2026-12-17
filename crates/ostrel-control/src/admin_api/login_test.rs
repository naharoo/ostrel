use axum::body::Body;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE};
use axum::http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::*;

const PATH: &str = "/api/v1/login";

fn configured() -> Router {
    login_route(Some(LoginDiscovery {
        issuer: "https://login.acme.com".to_owned(),
        client_id: "ostrel-cli".to_owned(),
        scopes: vec!["openid".to_owned(), "offline_access".to_owned()],
        audience: None,
    }))
}

async fn send(
    app: Router,
    method: Method,
    authorization: Option<&str>,
) -> (StatusCode, String, Value) {
    let mut request = Request::builder().method(method).uri(PATH);
    if let Some(value) = authorization {
        request = request.header(AUTHORIZATION, value);
    }
    let response = app
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .map_or_else(String::new, |value| value.to_str().unwrap().to_owned());
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        content_type,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn the_discovery_names_the_issuer_and_the_client_and_nothing_else() {
    let (status, content_type, body) = send(configured(), Method::GET, None).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_type, "application/json");
    assert_eq!(
        body,
        json!({"issuer": "https://login.acme.com", "clientId": "ostrel-cli", "scopes": ["openid", "offline_access"]})
    );
}

#[tokio::test]
async fn the_discovery_asks_for_no_token_and_ignores_one_that_is_presented() {
    let (status, _type, body) = send(configured(), Method::GET, Some("Bearer forged")).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["clientId"], "ostrel-cli");
}

#[tokio::test]
async fn a_node_without_a_cli_login_answers_a_not_found_problem() {
    let (status, content_type, body) = send(login_route(None), Method::GET, None).await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(content_type, "application/problem+json");
    assert_eq!(body["type"], "urn:ostrel:control:not-found");
    assert_eq!(body["title"], "Not found");
    assert_eq!(body["status"], 404);
    assert_eq!(
        body["detail"],
        "this control plane configures no `auth.control.cli`: use `OSTREL_TOKEN`"
    );
}

#[tokio::test]
async fn the_discovery_answers_nothing_but_a_get() {
    let (status, _type, _body) = send(configured(), Method::POST, None).await;

    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn a_method_but_get_is_answered_with_the_problem_every_other_route_gives() {
    for configured in [configured(), login_route(None)] {
        let (status, content_type, body) = send(configured, Method::POST, None).await;

        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(content_type, "application/problem+json");
        assert_eq!(body["type"], "urn:ostrel:control:method-not-allowed");
        assert_eq!(body["title"], "Method not allowed");
        assert_eq!(body["status"], 405);
        assert_eq!(
            body["detail"],
            "the Admin API serves this path with another method"
        );
    }
}

#[tokio::test]
async fn the_discovery_names_the_audience_the_cli_asks_the_issuer_for_when_the_config_has_one() {
    let app = login_route(Some(LoginDiscovery {
        issuer: "https://login.acme.com".to_owned(),
        client_id: "ostrel-cli".to_owned(),
        scopes: vec!["openid".to_owned()],
        audience: Some("https://ostrel.acme.example/api".to_owned()),
    }));

    let (_status, _type, body) = send(app, Method::GET, None).await;

    assert_eq!(
        body,
        json!({"issuer": "https://login.acme.com", "clientId": "ostrel-cli", "scopes": ["openid"], "audience": "https://ostrel.acme.example/api"})
    );
}
