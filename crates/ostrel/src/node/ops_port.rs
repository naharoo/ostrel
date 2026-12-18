//! The ops port: the probes a cluster watches a node with, and the metrics a scraper reads.

use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use ostrel_backend::wait_on;
use serde::{Deserialize, Serialize};

use ostrel_core::metrics::{Metrics, OPENMETRICS_CONTENT_TYPE};

use super::readiness::{Readiness, ReadinessCheck};

pub const LIVEZ_PATH: &str = "/livez";
pub const READYZ_PATH: &str = "/readyz";
pub const METRICS_PATH: &str = "/metrics";
/// The route a `preStop` hook asks to make the pod wait before it is stopped, on every Kubernetes version.
pub const PRESTOP_PATH: &str = "/prestop";

/// The longest a request of [`PRESTOP_PATH`] may ask to wait, which a pod's grace period has to cover.
const LONGEST_PRESTOP_WAIT: Duration = Duration::from_secs(60);

const PRESTOP_REFUSAL: &str = "seconds is a whole number of seconds from 0 to 60";

/// The Prometheus text exposition format a scraper reads `/metrics` as.
pub const METRICS_CONTENT_TYPE: &str = ostrel_core::metrics::CONTENT_TYPE;

/// What a probe answers when it holds.
const ALIVE: &str = "ok";

/// What a scrape of `/metrics` reads: the metrics a node holds, and what it samples at the scrape instead of
/// measuring along the way.
#[derive(Clone)]
pub struct Scrape {
    pub metrics: Arc<Metrics>,
    /// How many ops of the latest revisions are invalid.
    pub invalid_ops: Arc<dyn Fn() -> usize + Send + Sync>,
}

#[derive(Clone)]
struct OpsState {
    readiness: Arc<Readiness>,
    scrape: Scrape,
}

/// The 503 body of a node that is not ready: the conditions that do not hold.
#[derive(Serialize)]
struct NotReady {
    failing: Vec<&'static str>,
}

/// The ops port's routes. Nothing here is authenticated: the port is reachable inside the cluster only.
pub fn router(readiness: Arc<Readiness>, scrape: Scrape) -> Router {
    Router::new()
        .route(LIVEZ_PATH, get(livez))
        .route(READYZ_PATH, get(readyz))
        .route(METRICS_PATH, get(metrics))
        .route(PRESTOP_PATH, get(prestop))
        .with_state(OpsState { readiness, scrape })
}

/// Answers while this process's event loop runs. It reads nothing, least of all the Backend: a node whose
/// Backend is unreachable is one to stop sending calls to, never one to kill.
async fn livez() -> &'static str {
    ALIVE
}

async fn readyz(State(state): State<OpsState>) -> Response {
    let failing = state.readiness.failing();
    if failing.is_empty() {
        return ALIVE.into_response();
    }
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(NotReady {
            failing: failing.into_iter().map(ReadinessCheck::name).collect(),
        }),
    )
        .into_response()
}

#[derive(Deserialize)]
struct Wait {
    seconds: Option<String>,
}

/// Answers after the seconds it was asked to wait, on the node's clock. A `preStop` hook of a pod asks it, so the
/// pod keeps serving while the Service withdraws it; it reads nothing and answers the same whether or not the node
/// is ready.
async fn prestop(State(state): State<OpsState>, Query(wait): Query<Wait>) -> Response {
    let Some(seconds) = wait
        .seconds
        .as_deref()
        .and_then(|seconds| seconds.parse::<u64>().ok())
        .map(Duration::from_secs)
        .filter(|wait| *wait <= LONGEST_PRESTOP_WAIT)
    else {
        return (StatusCode::BAD_REQUEST, PRESTOP_REFUSAL).into_response();
    };
    wait_on(state.readiness.clock(), seconds).await;
    ALIVE.into_response()
}

/// The metrics of this node, with the ones that are sampled here read as they are now.
async fn metrics(State(state): State<OpsState>, headers: HeaderMap) -> Response {
    let Scrape {
        metrics,
        invalid_ops,
    } = &state.scrape;
    metrics.set_registry_invalid_ops(invalid_ops());
    if metrics.exemplars_on() && asks_for_openmetrics(&headers) {
        return (
            [(header::CONTENT_TYPE, OPENMETRICS_CONTENT_TYPE)],
            metrics.render_openmetrics(),
        )
            .into_response();
    }
    (
        [(header::CONTENT_TYPE, METRICS_CONTENT_TYPE)],
        metrics.render(),
    )
        .into_response()
}

/// Whether the scrape ranks `application/openmetrics-text` above every media range that asks for the text
/// format (`text/plain`, `text/*`, `*/*`). A range that cannot be read, or whose `q` is not a number from 0 to
/// 1, asks for nothing; a tie is the text format.
fn asks_for_openmetrics(headers: &HeaderMap) -> bool {
    let mut openmetrics = 0.0_f32;
    let mut text = 0.0_f32;
    for range in headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
    {
        let mut parts = range.split(';');
        let media = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
        let Some(quality) = parts.try_fold(1.0_f32, |quality, parameter| {
            let parameter = parameter.trim();
            match parameter.split_once('=') {
                Some((name, value)) if name.trim().eq_ignore_ascii_case("q") => value
                    .trim()
                    .parse::<f32>()
                    .ok()
                    .filter(|q| (0.0..=1.0).contains(q)),
                _ => Some(quality),
            }
        }) else {
            continue;
        };
        match media.as_str() {
            "application/openmetrics-text" => openmetrics = openmetrics.max(quality),
            "text/plain" | "text/*" | "*/*" => text = text.max(quality),
            _ => {}
        }
    }
    openmetrics > text
}

#[cfg(test)]
#[path = "ops_port_test.rs"]
mod ops_port_test;
