//! The routes of an `http` Listener: the call API of the HTTP edge, built from the parts of the node.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use ostrel_backend::Backend;
use ostrel_config::{ClusterConfig, HttpListenerConfig, ListenerConfig};
use ostrel_core::admission::authentication::CallerAuthentication;
use ostrel_core::admission::caller::CallerAuth;
use ostrel_core::armed_waits::BODY_READ_LABEL;
use ostrel_core::auth_failures::AuthFailures;
use ostrel_core::call_revision::{CallRevisions, CallTelling};
use ostrel_core::call_use_cases::CallUseCases;
use ostrel_core::drain::DrainSignal;
use ostrel_core::node_clock::NodeClock;
use ostrel_edge_http::cors::Cors;
use ostrel_edge_http::edge::{EdgeSettings, HttpEdge};
use ostrel_edge_http::http_calls::{HttpCalls, HttpCallsSettings, ReadTelling, TellingOf};
use ostrel_gateway_proto::identifiers::NodeId;
use ostrel_registry::latest_revisions::LatestRevisions;

use super::edge_waits::{body_read_wait, http_waits};
use super::wall_clock::wall_clock;

/// What an `http` Listener is built from.
pub(super) struct HttpParts<'a> {
    pub(super) calls: CallUseCases,
    pub(super) drain: DrainSignal,
    pub(super) caller_auth: CallerAuth,
    pub(super) backend: &'static dyn Backend,
    pub(super) latest: &'static LatestRevisions,
    pub(super) clock: &'static NodeClock,
    pub(super) node_id: NodeId,
    pub(super) config: &'a ClusterConfig,
    pub(super) failures: AuthFailures,
}

/// The routes that serve the call API on `listener`: every request of it, which the edge identifies, admits and
/// answers.
pub(super) fn http_routes(listener: &ListenerConfig, parts: HttpParts<'_>) -> Router {
    let HttpParts {
        calls,
        drain,
        caller_auth,
        backend,
        latest,
        clock,
        node_id,
        config,
        failures,
    } = parts;
    let http = listener.http.clone().unwrap_or_default();
    let allowed_prefixes = config.metadata.allowed_prefixes.clone();
    let settings = EdgeSettings {
        node_id,
        max_body_bytes: body_limit(&http, config),
        max_event_streams_per_user: event_streams_per_user(&http),
        body_read_timeout: body_read_timeout(&http),
        body_read: body_read_wait(clock, &BODY_READ_LABEL),
        cors: http
            .cors
            .as_ref()
            .map(|cors| Cors::new(cors, &allowed_prefixes)),
        allowed_prefixes,
    };
    let responses = HttpCalls::new(
        calls.clone(),
        listener.clone(),
        telling(backend, latest),
        http_waits(clock),
        calls_settings(&http, config),
        drain,
    );
    HttpEdge::new(
        Arc::clone(&calls.admit),
        CallerAuthentication::new(listener.clone(), caller_auth, wall_clock(clock))
            .counting(failures),
        settings,
        Arc::new(responses),
    )
    .router()
}

fn calls_settings(http: &HttpListenerConfig, config: &ClusterConfig) -> HttpCallsSettings {
    HttpCallsSettings {
        max_sync_wait: http.max_sync_wait.as_duration(),
        poll_interval: config.housekeeping.poll_interval.as_duration(),
        sse_keepalive_interval: http.sse_keepalive_interval.as_duration(),
        logged_user_attributes: config.observability.log_user_attributes.clone(),
    }
}

fn body_limit(http: &HttpListenerConfig, config: &ClusterConfig) -> usize {
    let bytes = http.max_body_bytes(config.caps.max_request_bytes).bytes();
    usize::try_from(bytes).unwrap_or(usize::MAX)
}

fn event_streams_per_user(http: &HttpListenerConfig) -> usize {
    usize::try_from(http.max_event_streams_per_user).unwrap_or(usize::MAX)
}

fn body_read_timeout(http: &HttpListenerConfig) -> Duration {
    http.body_read_timeout.as_duration()
}

/// The time a token request body has on a port: the `http.body_read_timeout` of a listener that sets it, the
/// default for a listener that sets no `http` and for the control port, which has none.
pub(super) fn token_body_read_timeout(http: Option<&HttpListenerConfig>) -> Duration {
    body_read_timeout(&http.cloned().unwrap_or_default())
}

/// Reads the revision a call ran under, from the Backend and the registry: never the latest in its place.
fn telling(backend: &'static dyn Backend, latest: &'static LatestRevisions) -> ReadTelling {
    Arc::new(move |of| {
        Box::pin(async move {
            let revisions = CallRevisions::new(backend, latest);
            let read = match of {
                TellingOf::Call(call_id) => revisions.of_call(call_id).await,
                TellingOf::Op { op, revision } => revisions.of_op(&op, revision).await,
            };
            read.map(CallTelling::from)
        })
    })
}

#[cfg(test)]
#[path = "http_edge_test.rs"]
mod http_edge_test;
