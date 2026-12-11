//! Binding and serving the ports of a node: the data Listeners, the control port and the ops port.

use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use axum::extract::{ConnectInfo, Request};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use hyper_util::server::graceful::GracefulShutdown;
use ostrel_backend::{Clock, wait_on};
use ostrel_config::HostPort;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::watch;
use tower::Service as _;

use super::drain::Switch;

/// An address a node could not take, which is a start it must abort.
#[derive(Debug, thiserror::Error)]
#[error("cannot bind {address}: {source}")]
pub struct BindFailed {
    pub address: String,
    #[source]
    pub source: io::Error,
}

/// An address a node took but could not start to listen on, which is a start it must abort: on Linux the
/// address another port of the node, or another process, listens on, as sockets that do not listen share one.
#[derive(Debug, thiserror::Error)]
#[error("cannot listen on {address}: {source}")]
pub struct ListenFailed {
    pub address: String,
    #[source]
    pub source: io::Error,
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
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "the address resolves to nothing",
        )
    })))
}

fn bind_socket(address: SocketAddr) -> io::Result<(tokio::net::TcpSocket, SocketAddr)> {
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

/// The connections a group of ports holds open, which a node cuts when its bound for closing them runs out.
#[derive(Clone)]
pub(super) struct Connections {
    shared: Arc<Shared>,
}

struct Shared {
    open: watch::Sender<usize>,
    cut: watch::Sender<bool>,
}

impl Connections {
    pub(super) fn new() -> Self {
        Self {
            shared: Arc::new(Shared {
                open: watch::Sender::new(0),
                cut: watch::Sender::new(false),
            }),
        }
    }

    /// How many of the tracked connections have not been dropped.
    pub(super) fn open(&self) -> usize {
        *self.shared.open.borrow()
    }

    /// Resolves once no tracked connection is open, which is when the tasks that served them have ended.
    pub(super) async fn none_open(&self) {
        let mut open = self.shared.open.subscribe();
        drop(open.wait_for(|open| *open == 0).await);
    }

    /// Counts `io` as open until it is dropped, and lets [`Connections::cut`] end it.
    pub(super) fn track<Io>(&self, io: Io) -> Tracked<Io> {
        self.shared.open.send_modify(|open| *open += 1);
        let mut cut = self.shared.cut.subscribe();
        Tracked {
            io,
            shared: Arc::clone(&self.shared),
            cut_seen: false,
            cut: Box::pin(async move {
                // The sender lives in `Shared`, which this connection holds, so the wait only ends by the cut.
                drop(cut.wait_for(|cut| *cut).await);
            }),
        }
    }

    /// Ends every connection that is open, and every one that is tracked later: their reads end and their
    /// writes fail, so the tasks that serve them finish and the sockets close. Answers how many were open.
    pub(super) fn cut(&self) -> usize {
        let open = self.open();
        let _was = self.shared.cut.send_replace(true);
        open
    }
}

impl Default for Connections {
    fn default() -> Self {
        Self::new()
    }
}

/// A connection that [`Connections`] counts and can cut.
pub(super) struct Tracked<Io> {
    io: Io,
    shared: Arc<Shared>,
    cut_seen: bool,
    cut: Pin<Box<dyn Future<Output = ()> + Send + Sync>>,
}

impl<Io> Tracked<Io> {
    fn is_cut(&mut self, cx: &mut Context<'_>) -> bool {
        if !self.cut_seen && self.cut.as_mut().poll(cx).is_ready() {
            self.cut_seen = true;
        }
        self.cut_seen
    }
}

impl<Io> Drop for Tracked<Io> {
    fn drop(&mut self) {
        self.shared.open.send_modify(|open| *open -= 1);
    }
}

impl<Io: AsyncRead + Unpin> AsyncRead for Tracked<Io> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.is_cut(cx) {
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl<Io: AsyncWrite + Unpin> AsyncWrite for Tracked<Io> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.is_cut(cx) {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        Pin::new(&mut self.io).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.is_cut(cx) {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        if self.is_cut(cx) {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        Pin::new(&mut self.io).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

/// A listener whose accepted connections are tracked.
struct Counting {
    listener: tokio::net::TcpListener,
    connections: Connections,
    clock: &'static dyn Clock,
}

impl Counting {
    /// Waits for the next connection, as [`accepted_through_errors`] does.
    async fn accept(&mut self) -> (Tracked<tokio::net::TcpStream>, SocketAddr) {
        let (io, address) = accepted_through_errors(self.clock, || self.listener.accept()).await;
        warn_if_nagle_stays_on(io.set_nodelay(true), &address);
        (self.connections.track(io), address)
    }
}

/// Waits for the next connection `accept` yields. An error that belongs to one connection is skipped; any other
/// (such as running out of file descriptors) is logged and waited out on `clock`, because it ends with whatever
/// caused it.
async fn accepted_through_errors<T, Accepting>(
    clock: &dyn Clock,
    mut accept: impl FnMut() -> Accepting,
) -> T
where
    Accepting: Future<Output = io::Result<T>>,
{
    loop {
        match accept().await {
            Ok(accepted) => return accepted,
            Err(error) if is_of_one_connection(&error) => {}
            Err(error) => {
                tracing::warn!(%error, "a port of this node could not accept a connection");
                wait_on(clock, ACCEPT_RETRY).await;
            }
        }
    }
}

const ACCEPT_RETRY: Duration = Duration::from_secs(1);

fn is_of_one_connection(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
    )
}

/// A connection whose no-delay could not be set carries on with Nagle's algorithm, which adds about 40 ms to a
/// call that meets a delayed acknowledgement: that is worth a warning, not a debug line.
fn warn_if_nagle_stays_on(set: io::Result<()>, address: &SocketAddr) {
    if let Err(error) = set {
        tracing::warn!(%error, %address, "an accepted connection kept Nagle's algorithm on");
    }
}

/// The streams a connection to the control port or the ops port may have open at once. The ops port does
/// not authenticate its clients, so a connection to it must not hold an unbounded number of streams; the
/// control port is bound the same way.
pub(super) const CONTROL_AND_OPS_STREAM_LIMIT: u32 = 100;

/// Says in the log, from the node's own task, that `listener` starts to be served, and serves `router` on it as
/// part of `switch`, its connections being counted in `connections`.
pub(super) fn serve_port(
    switch: &mut Switch,
    name: &'static str,
    listener: tokio::net::TcpListener,
    connections: &Connections,
    clock: &'static dyn Clock,
    router: Router,
    max_concurrent_streams: u32,
) {
    if let Ok(address) = listener.local_addr() {
        tracing::info!(%address, "this node serves a port");
    }
    let stop = switch.signal();
    switch.run(
        name,
        serving(
            listener,
            connections.clone(),
            clock,
            router,
            max_concurrent_streams,
            stop,
        ),
    );
}

/// Serves `router` until `stop`, then lets the connections it still holds close.
///
/// Every request carries the peer address of its connection as a `ConnectInfo<SocketAddr>`, because the Admin
/// API's audit records and the token endpoint's rate limits both read it. `max_concurrent_streams` is the
/// number of HTTP/2 streams a connection may have open at once.
pub(super) async fn serving(
    listener: tokio::net::TcpListener,
    connections: Connections,
    clock: &'static dyn Clock,
    router: Router,
    max_concurrent_streams: u32,
    stop: impl Future<Output = ()> + Send + 'static,
) {
    let mut listener = Counting {
        listener,
        connections,
        clock,
    };
    let mut builder = Builder::new(TokioExecutor::new());
    let _http2 = builder
        .http2()
        .max_concurrent_streams(Some(max_concurrent_streams));
    let draining = GracefulShutdown::new();
    let mut stop = std::pin::pin!(stop);
    loop {
        let (io, peer) = tokio::select! {
            accepted = listener.accept() => accepted,
            () = &mut stop => break,
        };
        let router = router.clone();
        let service = service_fn(move |request: Request<Incoming>| {
            let mut router = router.clone();
            async move {
                let mut request = request.map(axum::body::Body::new);
                let _earlier = request.extensions_mut().insert(ConnectInfo(peer));
                router.call(request).await
            }
        });
        let watcher = draining.watcher();
        let builder = builder.clone();
        drop(tokio::spawn(async move {
            let connection = builder.serve_connection(TokioIo::new(io), service);
            if let Err(error) = watcher.watch(connection).await {
                tracing::debug!(%error, %peer, "a connection ended with an error");
            }
        }));
    }
    drop(listener);
    draining.shutdown().await;
}

#[cfg(test)]
#[path = "serving_test.rs"]
mod serving_test;
