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

/// An address a node took but could not start to listen on, which is a start it must abort: on Linux the
/// address another port of the node, or another process, listens on, as sockets that do not listen share one.
#[derive(Debug, thiserror::Error)]
#[error("cannot listen on {address}: {source}")]
pub struct ListenFailed {
    pub address: String,
    #[source]
    pub source: std::io::Error,
}

/// An address a node has taken and does not yet listen on: a client that connects to it is refused, as it is
/// to an address nobody has, until the node listens.
pub struct Bound {
    socket: tokio::net::TcpSocket,
    address: SocketAddr,
    requested: String,
}

impl Bound {
    /// The address the node took, which differs from the requested one wherever that asked for port zero.
    pub fn local_addr(&self) -> SocketAddr {
        self.address
    }

    /// Starts to listen on the address, so that connections to it are accepted into its backlog until it is
    /// served.
    pub fn listen(self) -> Result<tokio::net::TcpListener, ListenFailed> {
        let listener = self.socket.listen(LISTEN_BACKLOG);
        let listener = listener.map_err(|source| ListenFailed {
            address: self.requested,
            source,
        })?;
        tracing::info!(address = %self.address, "this node listens on a port");
        Ok(listener)
    }
}

const LISTEN_BACKLOG: u32 = 1024;

/// Takes the address without listening on it, so that a port a node cannot have is a start that fails rather
/// than a node that answers on some of its ports, and no client can connect before every port is taken.
pub async fn bound(address: &HostPort) -> Result<Bound, BindFailed> {
    let requested = format!("{}:{}", address.host(), address.port());
    let failed = |source| BindFailed {
        address: requested.clone(),
        source,
    };
    let candidates = tokio::net::lookup_host(&requested).await.map_err(failed)?;
    let mut last_failure = None;
    for candidate in candidates {
        match bind_socket(candidate) {
            Ok((socket, address)) => {
                return Ok(Bound {
                    socket,
                    address,
                    requested: requested.clone(),
                });
            }
            Err(source) => last_failure = Some(source),
        }
    }
    Err(failed(last_failure.unwrap_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the address resolves to nothing",
        )
    })))
}

fn bind_socket(address: SocketAddr) -> std::io::Result<(tokio::net::TcpSocket, SocketAddr)> {
    let socket = if address.is_ipv4() {
        tokio::net::TcpSocket::new_v4()?
    } else {
        tokio::net::TcpSocket::new_v6()?
    };
    // A node that restarts must not be refused by the connections its previous run left in TIME_WAIT. On
    // Linux this also lets two sockets that do not listen share an address, so a duplicate surfaces at listen.
    #[cfg(unix)]
    socket.set_reuseaddr(true)?;
    socket.bind(address)?;
    let taken = socket.local_addr()?;
    Ok((socket, taken))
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
