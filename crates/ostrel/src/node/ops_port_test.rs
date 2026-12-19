use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use ostrel_backend::{Clock, ManualClock};
use ostrel_core::metrics::BuildInfo;
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_values::{NodeId, Ts};
use tower::ServiceExt as _;

use super::*;
use crate::node::readiness::BACKEND_FRESHNESS;

fn a_clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::new(
        Ts::try_from(1_800_000_000_000_000).expect("an instant"),
    ))
}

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
    let response = router(readiness, scrape)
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
    Arc::new(Readiness::starting(a_clock()))
}

fn ready() -> Arc<Readiness> {
    let readiness = Readiness::starting(a_clock());
    readiness.backend_answered();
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

#[tokio::test]
async fn readyz_follows_the_clock_across_the_freshness_window_and_the_probe_that_stamps_it() {
    let clock = a_clock();
    let readiness = Arc::new(Readiness::starting(Arc::clone(&clock) as Arc<dyn Clock>));
    for check in ReadinessCheck::ALL {
        readiness.satisfy(check);
    }
    let backend = ostrel_backend_memory::MemoryBackend::new(Arc::new(ostrel_backend::SystemClock));
    crate::node::housekeeping::probe_once(&backend, &readiness)
        .await
        .expect("the Backend answers the probe");
    let mut seen = Vec::new();

    clock
        .advance(BACKEND_FRESHNESS)
        .expect("the test clock stays in range");
    seen.push(get(Arc::clone(&readiness), READYZ_PATH).await.status);
    clock
        .advance(Duration::from_micros(1))
        .expect("the test clock stays in range");
    let held = get(Arc::clone(&readiness), READYZ_PATH).await;
    seen.push(held.status);
    crate::node::housekeeping::probe_once(&backend, &readiness)
        .await
        .expect("the Backend answers the probe");
    let released = get(Arc::clone(&readiness), READYZ_PATH).await;
    seen.push(released.status);

    assert_eq!(
        seen,
        [
            StatusCode::OK,
            StatusCode::SERVICE_UNAVAILABLE,
            StatusCode::OK
        ],
        "200 at the edge of the window, 503 a microsecond past it while the probe is held, 200 once it ran"
    );
    assert_eq!(held.body, r#"{"failing":["backend_reachable"]}"#);
    assert_eq!(released.body, "ok");
}

const OPENMETRICS: &str = "application/openmetrics-text; version=1.0.0; charset=utf-8";

fn metrics_with_exemplars(on: bool) -> Arc<Metrics> {
    Arc::new(
        Metrics::new(
            NodeId::generate(),
            true,
            &BuildInfo {
                version: "test",
                protocol: "test",
            },
        )
        .with_exemplars(on),
    )
}

/// What `/metrics` answered a scrape that sent each of `accepts` as an `Accept` header.
async fn scraped_accepting(metrics: &Arc<Metrics>, accepts: &[&[u8]]) -> Answered {
    let mut request = Request::builder().uri(METRICS_PATH);
    for accept in accepts {
        request = request.header(
            header::ACCEPT,
            header::HeaderValue::from_bytes(accept).expect("a header value"),
        );
    }
    let response = router(ready(), scraping(metrics, 0))
        .oneshot(request.body(Body::empty()).expect("the request builds"))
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

#[tokio::test]
async fn a_scrape_gets_the_format_its_accept_header_ranks_highest_and_the_text_format_otherwise() {
    let metrics = metrics_with_exemplars(true);
    let asks: [(&[&[u8]], &str); 14] = [
        (&[b"application/openmetrics-text"], OPENMETRICS),
        (&[b"application/openmetrics-text; version=1.0.0"], OPENMETRICS),
        (
            &[b"application/openmetrics-text;version=1.0.0;q=0.6,text/plain;version=0.0.4;q=0.5,*/*;q=0.1"],
            OPENMETRICS,
        ),
        (&[b"text/plain;q=0.2", b"application/openmetrics-text;q=0.3"], OPENMETRICS),
        (&[b"APPLICATION/OpenMetrics-Text"], OPENMETRICS),
        (&[b"application/openmetrics-text;q=0.4,text/plain;q=0.5"], METRICS_CONTENT_TYPE),
        (&[b"application/openmetrics-text;q=0.5,text/plain;q=0.5"], METRICS_CONTENT_TYPE),
        (&[b"text/plain, application/openmetrics-text"], METRICS_CONTENT_TYPE),
        (&[b"application/openmetrics-text,*/*"], METRICS_CONTENT_TYPE),
        (&[b"*/*"], METRICS_CONTENT_TYPE),
        (&[b"application/json"], METRICS_CONTENT_TYPE),
        (&[b"application/openmetrics-text;q=0"], METRICS_CONTENT_TYPE),
        (&[b"application/openmetrics-text;q=abc"], METRICS_CONTENT_TYPE),
        (&[b"application/openmetrics-text;q=1.5", b"\xff\xfe"], METRICS_CONTENT_TYPE),
    ];

    for (accepts, content_type) in asks {
        let answered = scraped_accepting(&metrics, accepts).await;

        assert_eq!(answered.status, StatusCode::OK, "{accepts:?}");
        assert_eq!(answered.content_type, content_type, "{accepts:?}");
    }
}

#[tokio::test]
async fn a_scrape_that_sends_no_accept_header_gets_the_text_format_byte_for_byte() {
    let metrics = metrics_with_exemplars(true);

    let answered = scraped_accepting(&metrics, &[]).await;

    assert_eq!(answered.content_type, METRICS_CONTENT_TYPE);
    assert_eq!(answered.body, metrics.render());
}

#[tokio::test]
async fn a_scrape_that_asks_for_openmetrics_gets_one_document_of_both_registries() {
    let metrics = metrics_with_exemplars(true);

    let answered = scraped_accepting(&metrics, &[b"application/openmetrics-text"]).await;

    assert_eq!(answered.body, metrics.render_openmetrics());
    assert_eq!(
        answered.body.matches("# EOF").count(),
        1,
        "{}",
        answered.body
    );
}

#[tokio::test]
async fn with_exemplars_off_a_scrape_that_asks_for_openmetrics_gets_the_text_format() {
    let metrics = metrics_with_exemplars(false);

    let answered = scraped_accepting(&metrics, &[b"application/openmetrics-text"]).await;

    assert_eq!(answered.content_type, METRICS_CONTENT_TYPE);
    assert_eq!(answered.body, metrics.render());
}

/// The ops port on a node whose clock the test holds, and a request for `path` that is not yet polled.
fn on_a_held_clock() -> (Arc<ManualClock>, Arc<Readiness>) {
    let clock = a_clock();
    (
        Arc::clone(&clock),
        Arc::new(Readiness::starting(clock as Arc<dyn Clock>)),
    )
}

fn polled_once<T>(waiting: std::pin::Pin<&mut impl Future<Output = T>>) -> std::task::Poll<T> {
    waiting.poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
}

#[tokio::test]
async fn prestop_answers_ok_only_once_the_clock_of_the_node_has_passed_the_seconds_it_was_asked_to_wait()
 {
    let (clock, readiness) = on_a_held_clock();
    let mut waiting = std::pin::pin!(get(readiness, "/prestop?seconds=5"));
    assert!(polled_once(waiting.as_mut()).is_pending());

    clock
        .advance(Duration::from_secs(4))
        .expect("the clock moves");
    assert!(
        polled_once(waiting.as_mut()).is_pending(),
        "a second early it still waits"
    );
    clock
        .advance(Duration::from_secs(1))
        .expect("the clock moves");
    let answered = tokio::time::timeout(Duration::from_secs(60), waiting)
        .await
        .expect("the wait ends once the clock reached it");

    assert_eq!(
        (answered.status, answered.body.as_str()),
        (StatusCode::OK, "ok")
    );
}

#[tokio::test]
async fn prestop_for_no_seconds_answers_at_once_and_so_does_a_request_that_names_none_as_a_refusal()
{
    let (_clock, readiness) = on_a_held_clock();

    let none = get(Arc::clone(&readiness), "/prestop?seconds=0").await;
    let unnamed = get(Arc::clone(&readiness), "/prestop").await;
    let negative = get(Arc::clone(&readiness), "/prestop?seconds=-1").await;
    let text = get(readiness, "/prestop?seconds=soon").await;

    assert_eq!(none.status, StatusCode::OK);
    for refused in [unnamed, negative, text] {
        assert_eq!(refused.status, StatusCode::BAD_REQUEST);
        assert_eq!(
            refused.body,
            "seconds is a whole number of seconds from 0 to 60"
        );
    }
}

#[tokio::test]
async fn prestop_waits_at_most_sixty_seconds_and_refuses_more() {
    let (clock, readiness) = on_a_held_clock();
    let mut longest = std::pin::pin!(get(Arc::clone(&readiness), "/prestop?seconds=60"));
    assert!(polled_once(longest.as_mut()).is_pending());
    clock
        .advance(Duration::from_secs(60))
        .expect("the clock moves");
    let answered = tokio::time::timeout(Duration::from_secs(60), longest)
        .await
        .expect("the longest wait ends");
    assert_eq!(answered.status, StatusCode::OK);

    let over = get(readiness, "/prestop?seconds=61").await;

    assert_eq!(over.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn prestop_answers_the_same_while_the_node_drains_and_is_not_ready() {
    let (_clock, readiness) = on_a_held_clock();

    let answered = get(readiness, "/prestop?seconds=0").await;

    assert_eq!(
        answered.status,
        StatusCode::OK,
        "a node that is not ready is the one a stop waits on"
    );
}
