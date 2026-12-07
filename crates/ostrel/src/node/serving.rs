//! Binding and serving the ports of a node: the data Listeners, the control port and the ops port.

use std::future::Future;
use std::net::SocketAddr;

use axum::Router;
use ostrel_config::HostPort;

use super::drain::Switch;

/// An address a node could not take, which is a start it must abort.
#[derive(Debug, thiserror::Error)]
#[error("cannot bind {address}: {source}")]
pub struct BindFailed {
    pub address: String,
    #[source]
    pub source: std::io::Error,
}

/// Takes the address, so that a port a node cannot have is a start that fails rather than a node that
/// answers on some of its ports.
pub async fn bound(address: &HostPort) -> Result<tokio::net::TcpListener, BindFailed> {
    let address = format!("{}:{}", address.host(), address.port());
    tokio::net::TcpListener::bind(&address)
        .await
        .map_err(|source| BindFailed { address, source })
}

/// Says in the log, from the node's own task, that `listener` starts to be served, and serves `router` on it as
/// part of `switch`.
pub fn serve_port(
    switch: &mut Switch,
    name: &'static str,
    listener: tokio::net::TcpListener,
    router: Router,
) {
    if let Ok(address) = listener.local_addr() {
        tracing::info!(%address, "this node serves a port");
    }
    let stop = switch.signal();
    switch.run(name, serving(listener, router, stop));
}

/// Serves `router` until `stop`, then lets the connections it still holds close.
///
/// Every router is served with the peer address attached, because the Admin API's audit records and the
/// token endpoint's rate limits both read it.
pub async fn serving(
    listener: tokio::net::TcpListener,
    router: Router,
    stop: impl Future<Output = ()> + Send + 'static,
) {
    let served = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(stop)
    .await;
    if let Err(error) = served {
        tracing::error!(%error, "a port of this node stopped serving");
    }
}

#[cfg(test)]
#[path = "serving_test.rs"]
mod serving_test;
