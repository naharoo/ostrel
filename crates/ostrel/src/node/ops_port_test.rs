use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use tower::ServiceExt as _;

use super::*;

/// What the ops port answered: its status, its content type and its body.
struct Answered {
    status: StatusCode,
    content_type: String,
    body: String,
}

async fn get(readiness: Arc<Readiness>, path: &str) -> Answered {
    let response = router(readiness)
        .oneshot(
            Request::builder()
                .uri(path)
                .body(Body::empty())
                .expect("the request builds"),
        )
        .await
        .expect("the ops port answers");
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("the body reads");
    Answered {
        status,
        content_type,
        body: String::from_utf8(body.to_vec()).expect("the body is text"),
    }
}

fn starting() -> Arc<Readiness> {
    Arc::new(Readiness::starting())
}

fn ready() -> Arc<Readiness> {
    let readiness = Readiness::starting();
    let now = Instant::now();
    readiness.backend_answered(now);
    for check in ReadinessCheck::ALL {
        if check != ReadinessCheck::BackendReachable {
            readiness.satisfy(check);
        }
    }
    Arc::new(readiness)
}

#[tokio::test]
async fn livez_answers_while_the_process_runs_whatever_the_backend_does() {
    let answered = get(starting(), LIVEZ_PATH).await;

    assert_eq!(
        answered.status,
        StatusCode::OK,
        "the backend has never answered and the node is not ready, and it is still alive"
    );
    assert_eq!(answered.body, "ok");
}

#[tokio::test]
async fn readyz_answers_ok_once_every_check_holds() {
    let answered = get(ready(), READYZ_PATH).await;

    assert_eq!(answered.status, StatusCode::OK);
    assert_eq!(answered.body, "ok");
}

#[tokio::test]
async fn readyz_lists_every_check_that_does_not_hold() {
    let answered = get(starting(), READYZ_PATH).await;

    assert_eq!(answered.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answered.content_type, "application/json");
    assert_eq!(
        answered.body,
        r#"{"failing":["backend_reachable","contracts_loaded","signing_keys_loaded","config_valid","not_draining"]}"#
    );
}

#[tokio::test]
async fn readyz_names_the_one_check_that_does_not_hold() {
    let draining = ready();
    draining.withdraw(ReadinessCheck::NotDraining);

    let answered = get(draining, READYZ_PATH).await;

    assert_eq!(answered.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answered.body, r#"{"failing":["not_draining"]}"#);
}

#[tokio::test]
async fn metrics_answers_in_the_text_format_a_scraper_reads() {
    let answered = get(ready(), METRICS_PATH).await;

    assert_eq!(answered.status, StatusCode::OK);
    assert_eq!(answered.content_type, METRICS_CONTENT_TYPE);
}

#[tokio::test]
async fn the_ops_port_serves_nothing_else() {
    let answered = get(ready(), "/anything-else").await;

    assert_eq!(answered.status, StatusCode::NOT_FOUND);
}
