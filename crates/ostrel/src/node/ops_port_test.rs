use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use ostrel_core::metrics::BuildInfo;
use ostrel_proto::identifiers::{NodeId, OpId};
use tower::ServiceExt as _;

use super::*;

/// What the ops port answered: its status, its content type and its body.
struct Answered {
    status: StatusCode,
    content_type: String,
    body: String,
}

fn metrics() -> Arc<Metrics> {
    Arc::new(Metrics::new(
        NodeId::generate(),
        true,
        &BuildInfo {
            version: "test",
            protocol: "test",
        },
    ))
}

fn scraping(metrics: &Arc<Metrics>, invalid_ops: usize) -> Scrape {
    Scrape {
        metrics: Arc::clone(metrics),
        invalid_ops: Arc::new(move || invalid_ops),
    }
}

async fn get(readiness: Arc<Readiness>, path: &str) -> Answered {
    get_scraped(readiness, scraping(&metrics(), 0), path).await
}

async fn get_scraped(readiness: Arc<Readiness>, scrape: Scrape, path: &str) -> Answered {
    let response = router_reading(readiness, scrape, the_instant_of_the_answer)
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

/// The one instant every test's Backend answers at and every `/readyz` is judged at, so no freshness window
/// is measured against real time.
fn the_instant_of_the_answer() -> Instant {
    static AT: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *AT.get_or_init(Instant::now)
}

fn starting() -> Arc<Readiness> {
    Arc::new(Readiness::starting())
}

fn ready() -> Arc<Readiness> {
    let readiness = Readiness::starting();
    readiness.backend_answered(the_instant_of_the_answer());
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
        r#"{"failing":["backend_reachable","contracts_loaded","signing_keys_loaded","config_valid","not_draining","tasks_running"]}"#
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

#[tokio::test]
async fn metrics_answers_the_exposition_of_the_nodes_metrics() {
    let metrics = metrics();
    let op: OpId = "acme.orders.v1.Orders/Legacy".parse().expect("an op id");
    metrics.deprecated_call_admitted(&op);

    let answered = get_scraped(ready(), scraping(&metrics, 0), METRICS_PATH).await;

    assert_eq!(answered.status, StatusCode::OK);
    assert_eq!(answered.body, metrics.render());
    assert!(
        answered.body.lines().any(|line| {
            line.starts_with("ostrel_deprecated_calls_total{")
                && line.contains("op=\"acme.orders.v1.Orders/Legacy\"")
        }),
        "{}",
        answered.body
    );
}

#[tokio::test]
async fn a_scrape_samples_the_invalid_ops_of_the_registry_as_they_are_then() {
    let metrics = metrics();
    let invalid = Arc::new(std::sync::atomic::AtomicUsize::new(3));
    let sampled = Arc::clone(&invalid);
    let scrape = Scrape {
        metrics: Arc::clone(&metrics),
        invalid_ops: Arc::new(move || sampled.load(std::sync::atomic::Ordering::Relaxed)),
    };

    let first = get_scraped(ready(), scrape.clone(), METRICS_PATH).await;
    invalid.store(1, std::sync::atomic::Ordering::Relaxed);
    let second = get_scraped(ready(), scrape, METRICS_PATH).await;

    let value = |exposition: &str| {
        exposition
            .lines()
            .find(|line| line.starts_with("ostrel_registry_invalid_ops{"))
            .and_then(|line| line.rsplit_once(' '))
            .map(|(_series, value)| value.to_owned())
    };
    assert_eq!(value(&first.body), Some("3".to_owned()));
    assert_eq!(value(&second.body), Some("1".to_owned()));
}

#[tokio::test]
async fn readyz_names_the_tasks_check_when_a_task_the_node_needs_ended() {
    let ended = ready();
    ended.withdraw(ReadinessCheck::TasksRunning);

    let answered = get(ended, READYZ_PATH).await;

    assert_eq!(answered.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answered.body, r#"{"failing":["tasks_running"]}"#);
}
