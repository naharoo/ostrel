//! The ops port: the probes a cluster watches a node with, and the metrics a scraper reads.

use std::sync::Arc;
use std::time::Instant;

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::Serialize;

use ostrel_core::metrics::Metrics;

use super::readiness::{Readiness, ReadinessCheck};

pub const LIVEZ_PATH: &str = "/livez";
pub const READYZ_PATH: &str = "/readyz";
pub const METRICS_PATH: &str = "/metrics";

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
    now: fn() -> Instant,
}

/// The 503 body of a node that is not ready: the conditions that do not hold.
#[derive(Serialize)]
struct NotReady {
    failing: Vec<&'static str>,
}

/// The ops port's routes. Nothing here is authenticated: the port is reachable inside the cluster only.
pub fn router(readiness: Arc<Readiness>, scrape: Scrape) -> Router {
    router_reading(readiness, scrape, Instant::now)
}

/// [`router`] with the instant `/readyz` judges the Backend's freshness at supplied by the caller.
pub fn router_reading(readiness: Arc<Readiness>, scrape: Scrape, now: fn() -> Instant) -> Router {
    Router::new()
        .route(LIVEZ_PATH, get(livez))
        .route(READYZ_PATH, get(readyz))
        .route(METRICS_PATH, get(metrics))
        .with_state(OpsState {
            readiness,
            scrape,
            now,
        })
}

/// Answers while this process's event loop runs. It reads nothing, least of all the Backend: a node whose
/// Backend is unreachable is one to stop sending calls to, never one to kill.
async fn livez() -> &'static str {
    ALIVE
}

async fn readyz(State(state): State<OpsState>) -> Response {
    let failing = state.readiness.failing((state.now)());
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

/// The metrics of this node, with the ones that are sampled here read as they are now.
async fn metrics(State(state): State<OpsState>) -> Response {
    let Scrape {
        metrics,
        invalid_ops,
    } = &state.scrape;
    metrics.set_registry_invalid_ops(invalid_ops());
    (
        [(header::CONTENT_TYPE, METRICS_CONTENT_TYPE)],
        metrics.render(),
    )
        .into_response()
}

#[cfg(test)]
#[path = "ops_port_test.rs"]
mod ops_port_test;
