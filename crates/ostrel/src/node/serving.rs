//! Binding and serving the ports of a node: the data Listeners, the control port and the ops port.

use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::{ConnectInfo, Request};
use hyper::body::Incoming;
use hyper::rt::{Sleep, Timer};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder;
use hyper_util::server::graceful::GracefulShutdown;
use ostrel_backend::{Clock, wait_on};
use ostrel_config::HostPort;
use ostrel_core::open_count::{Open, OpenCount};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, watch};
use tower::Service as _;

use super::drain::Switch;
use super::tls::{Reload, Reloadable};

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
            slot: None,
            counted: None,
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
    /// The place the connection holds under its port's `max_connections`, given back before it stops counting
    /// as open, so that a port with nothing open has every place free.
    slot: Option<OwnedSemaphorePermit>,
    /// The connection's place in its port's gauge of open connections, given back with the place, before the
    /// connection stops counting as open, so that whoever sees the last connection gone sees the gauge at zero.
    counted: Option<Open>,
    shared: Arc<Shared>,
    cut_seen: bool,
    cut: Pin<Box<dyn Future<Output = ()> + Send + Sync>>,
}

impl<Io> Tracked<Io> {
    /// Takes a place of the port, if it has a limit and one is free, and counts the connection in the port's
    /// gauge; answers false, counting nothing, for a connection the port is too full to hold.
    fn given_a_place(
        &mut self,
        places: Option<&Arc<Semaphore>>,
        count: Option<&OpenCount>,
    ) -> bool {
        if let Some(places) = places {
            let Ok(place) = Arc::clone(places).try_acquire_owned() else {
                return false;
            };
            self.slot = Some(place);
        }
        self.counted = count.map(OpenCount::enter);
        true
    }

    fn is_cut(&mut self, cx: &mut Context<'_>) -> bool {
        if !self.cut_seen && self.cut.as_mut().poll(cx).is_ready() {
            self.cut_seen = true;
        }
        self.cut_seen
    }
}

impl<Io> Drop for Tracked<Io> {
    fn drop(&mut self) {
        drop(self.slot.take());
        drop(self.counted.take());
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

/// What a port does with its connections: the TLS it terminates, how many it holds, and the HTTP/2 PING that
/// ends a peer that stopped answering.
#[derive(Clone)]
pub(super) struct Transport {
    /// The number of HTTP/2 streams a connection may have open at once.
    max_concurrent_streams: u32,
    /// Absent: the port serves plaintext, as a node behind a mesh or an ingress that terminates TLS does.
    tls: Option<Reloadable>,
    /// Absent: the port holds as many connections as it is offered.
    max_connections: Option<u32>,
    /// Absent: a connection may hold its place however long it sends no request.
    first_request_bound: Option<Duration>,
    /// Absent: an HTTP/1.1 connection may idle between two requests however long it likes.
    http1_idle_bound: Option<Duration>,
    /// Absent: the port sends no PING.
    keepalive: Option<Keepalive>,
    /// Absent: the open connections of the port are not counted in a metric.
    open_count: Option<OpenCount>,
}

/// The HTTP/2 PING of a port: one after `interval` of silence, and a peer that has not answered `timeout`
/// after it is cut. Both run on the node's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Keepalive {
    pub(super) interval: Duration,
    pub(super) timeout: Duration,
}

impl Transport {
    /// The transport of a data Listener, whose connection limit and keepalive its config states.
    pub(super) fn of_listener(
        listener: &ostrel_config::ListenerConfig,
        tls: Option<Reloadable>,
    ) -> Self {
        Self {
            max_concurrent_streams: listener.max_concurrent_streams_per_connection,
            tls,
            max_connections: Some(listener.max_connections),
            first_request_bound: Some(FIRST_REQUEST_BOUND),
            http1_idle_bound: Some(
                listener.keepalive.interval.as_duration()
                    + listener.keepalive.timeout.as_duration(),
            ),
            keepalive: Some(Keepalive {
                interval: listener.keepalive.interval.as_duration(),
                timeout: listener.keepalive.timeout.as_duration(),
            }),
            open_count: None,
        }
    }

    /// The same transport, whose connections `count` counts for as long as each holds a place of the port.
    pub(super) fn counted(self, count: OpenCount) -> Self {
        Self {
            open_count: Some(count),
            ..self
        }
    }
}

impl From<u32> for Transport {
    /// Plaintext, no connection limit and no PING, with `max_concurrent_streams` streams for a connection:
    /// the control port and the ops port.
    fn from(max_concurrent_streams: u32) -> Self {
        Self {
            max_concurrent_streams,
            tls: None,
            max_connections: None,
            first_request_bound: None,
            http1_idle_bound: None,
            keepalive: None,
            open_count: None,
        }
    }
}

/// How often a port that terminates TLS looks at its certificate and key files again.
pub(super) const TLS_RELOAD_INTERVAL: Duration = Duration::from_secs(5);

/// How long a client has to complete the TLS handshake of a connection that holds one of the places of its port.
const TLS_HANDSHAKE_BOUND: Duration = Duration::from_secs(10);

/// How long a connection of a port with a connection limit may hold its place before its first request
/// arrives, counted from the accept of a plaintext connection and from the end of the handshake of a TLS one.
const FIRST_REQUEST_BOUND: Duration = Duration::from_secs(30);

/// How often a port that is full says so: the refusals between two lines are counted in the second.
const REFUSAL_LOG_INTERVAL: Duration = Duration::from_secs(10);

/// Says in the log, from the node's own task, that `listener` starts to be served, and serves `router` on it as
/// part of `switch`, its connections being counted in `connections`.
pub(super) fn serve_port(
    switch: &mut Switch,
    name: &'static str,
    listener: tokio::net::TcpListener,
    connections: &Connections,
    clock: &'static dyn Clock,
    router: Router,
    transport: impl Into<Transport>,
) {
    if let Ok(address) = listener.local_addr() {
        tracing::info!(%address, "this node serves a port");
    }
    let stop = switch.signal();
    let transport = transport.into();
    switch.run(
        name,
        serving(
            listener,
            connections.clone(),
            clock,
            router,
            transport,
            stop,
        ),
    );
}

/// Serves `router` until `stop`, then lets the connections it still holds close.
///
/// Every request carries the peer address of its connection as a `ConnectInfo<SocketAddr>`, because the Admin
/// API's audit records and the token endpoint's rate limits both read it.
///
/// A connection past `max_connections` is closed as it is accepted, before a byte of it is read, and the
/// connections already open are not touched. The PING of the transport waits on `clock`.
pub(super) async fn serving(
    listener: tokio::net::TcpListener,
    connections: Connections,
    clock: &'static dyn Clock,
    router: Router,
    transport: impl Into<Transport>,
    stop: impl Future<Output = ()> + Send + 'static,
) {
    let transport = transport.into();
    let places = transport
        .max_connections
        .map(|max| Arc::new(Semaphore::new(usize::try_from(max).unwrap_or(usize::MAX))));
    let mut listener = Counting {
        listener,
        connections,
        clock,
    };
    let builder = connection_builder(clock, &transport);
    let draining = GracefulShutdown::new();
    let mut stop = std::pin::pin!(stop);
    let mut refusals = RefusalLog::new(clock);
    let reloading = transport.tls.clone().filter(Reloadable::reloads);
    let mut reload_due = Box::pin(reload_wait(clock, reloading.is_some()));
    loop {
        let (mut io, peer) = tokio::select! {
            accepted = listener.accept() => accepted,
            () = &mut stop => break,
            () = &mut reload_due => {
                reload_due = Box::pin(reload_wait(clock, reloading.is_some()));
                if let Some(tls) = &reloading {
                    drop(begin_look(tls.clone()));
                }
                continue;
            }
        };
        if !io.given_a_place(places.as_ref(), transport.open_count.as_ref()) {
            refusals.refused(peer);
            continue;
        }
        let first_request = Arc::new(Notify::new());
        let requested = Arc::new(AtomicBool::new(false));
        let service = service_fn({
            let router = router.clone();
            let first_request = Arc::clone(&first_request);
            let requested = Arc::clone(&requested);
            move |request: Request<Incoming>| {
                requested.store(true, Ordering::Release);
                first_request.notify_one();
                let mut router = router.clone();
                async move {
                    let mut request = request.map(axum::body::Body::new);
                    let _earlier = request.extensions_mut().insert(ConnectInfo(peer));
                    router.call(request).await
                }
            }
        });
        let watcher = draining.watcher();
        let builder = with_first_request_timer(builder.clone(), clock, &transport, requested);
        let acceptor = transport.tls.as_ref().map(Reloadable::acceptor);
        let bound = transport.first_request_bound;
        drop(tokio::spawn(async move {
            let waiting = FirstRequest {
                clock,
                arrived: &first_request,
                bound,
            };
            let ended = match acceptor {
                None => {
                    waiting
                        .within(watcher.watch(builder.serve_connection(TokioIo::new(io), service)))
                        .await
                }
                Some(acceptor) => {
                    let handshake = tokio::select! {
                        shaken = acceptor.accept(io) => shaken,
                        () = wait_on(clock, TLS_HANDSHAKE_BOUND) => {
                            tracing::debug!(%peer, "a client did not complete the TLS handshake in time");
                            return;
                        }
                    };
                    match handshake {
                        Ok(secured) => {
                            waiting
                                .within(watcher.watch(
                                    builder.serve_connection(TokioIo::new(secured), service),
                                ))
                                .await
                        }
                        Err(error) => {
                            tracing::debug!(%error, %peer, "a TLS handshake failed");
                            return;
                        }
                    }
                }
            };
            match ended {
                Some(Ok(())) => {}
                Some(Err(error)) => {
                    tracing::debug!(%error, %peer, "a connection ended with an error");
                }
                None => tracing::debug!(%peer, "a client sent no request in time"),
            }
        }));
    }
    drop(listener);
    draining.shutdown().await;
}

/// The wait for the next look at the TLS files of a port, which never ends for a port that has none.
async fn reload_wait(clock: &dyn Clock, reloads: bool) {
    if reloads {
        wait_on(clock, TLS_RELOAD_INTERVAL).await;
    } else {
        std::future::pending::<()>().await;
    }
}

/// Begins a look at the TLS files of a port on a blocking thread, so that a read that stalls holds up the look and
/// never an accept. The wait for the next look is made at once, and a look that is still going on is not begun
/// again. The look says what it refused on the subscriber of the task that began it.
fn begin_look(tls: Reloadable) -> tokio::task::JoinHandle<Option<Reload>> {
    on_blocking_thread(move || tls.reload_unless_going_on())
}

fn on_blocking_thread(
    look: impl FnOnce() -> Option<Reload> + Send + 'static,
) -> tokio::task::JoinHandle<Option<Reload>> {
    let logging = tracing::dispatcher::get_default(Clone::clone);
    tokio::task::spawn_blocking(move || {
        tracing::dispatcher::with_default(&logging, || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(look)).unwrap_or_else(|_panic| {
                tracing::error!("a look at the TLS files of a port panicked; the port keeps the material it serves");
                None
            })
        })
    })
}

/// How the connections of a port speak HTTP: the streams HTTP/2 allows, the PING that ends a silent peer and
/// the wait for the next request of an HTTP/1.1 connection, which run on the node's clock.
fn connection_builder(clock: &'static dyn Clock, transport: &Transport) -> Builder<TokioExecutor> {
    let mut builder = Builder::new(TokioExecutor::new());
    let mut http2 = builder.http2();
    let _http2 = http2.max_concurrent_streams(Some(transport.max_concurrent_streams));
    if let Some(keepalive) = transport.keepalive {
        let _http2 = http2
            .timer(ClockTimer::new(clock))
            .keep_alive_interval(Some(keepalive.interval))
            .keep_alive_timeout(keepalive.timeout);
    }
    if let Some(bound) = transport.http1_idle_bound {
        let _http1 = builder
            .http1()
            .timer(ClockTimer::new(clock))
            .header_read_timeout(bound);
    }
    builder
}

/// The bound on the time a connection holds its place without a request.
struct FirstRequest<'a> {
    clock: &'static dyn Clock,
    arrived: &'a Notify,
    bound: Option<Duration>,
}

impl FirstRequest<'_> {
    /// Runs `serving`, and drops it, ending the connection, if no request has reached its service when the
    /// bound runs out. A connection that did send one is not bound again: from then on its HTTP/2 PING, where
    /// the port has one, ends a peer that stopped answering.
    async fn within<T>(&self, serving: impl Future<Output = T>) -> Option<T> {
        let Some(bound) = self.bound else {
            return Some(serving.await);
        };
        let mut serving = std::pin::pin!(serving);
        tokio::select! {
            ended = &mut serving => Some(ended),
            () = self.no_request_within(bound) => None,
        }
    }

    async fn no_request_within(&self, bound: Duration) {
        tokio::select! {
            () = self.arrived.notified() => std::future::pending().await,
            () = wait_on(self.clock, bound) => {}
        }
    }
}

/// Says that a port is full, at most once in [`REFUSAL_LOG_INTERVAL`] on the node's clock, counting the
/// connections it refused since it last said so: a peer that can reach the port does not set the log rate.
struct RefusalLog {
    clock: &'static dyn Clock,
    last_said: Option<Duration>,
    unsaid: u64,
}

impl RefusalLog {
    fn new(clock: &'static dyn Clock) -> Self {
        Self {
            clock,
            last_said: None,
            unsaid: 0,
        }
    }

    fn refused(&mut self, peer: SocketAddr) {
        self.unsaid = self.unsaid.saturating_add(1);
        let now = self.clock.monotonic_now();
        let said_lately = self
            .last_said
            .is_some_and(|said| now.saturating_sub(said) < REFUSAL_LOG_INTERVAL);
        if said_lately {
            return;
        }
        tracing::warn!(
            %peer,
            refused = self.unsaid,
            "a connection was refused: the port holds as many as `max_connections` allows"
        );
        self.last_said = Some(now);
        self.unsaid = 0;
    }
}

/// The timer of a connection's HTTP/2 PING, which reads and waits on the node's clock.
#[derive(Clone)]
struct ClockTimer {
    clock: &'static dyn Clock,
    origin: Instant,
    origin_reading: Duration,
}

impl ClockTimer {
    fn new(clock: &'static dyn Clock) -> Self {
        Self {
            clock,
            origin: Instant::now(),
            origin_reading: clock.monotonic_now(),
        }
    }
}

impl Timer for ClockTimer {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Sleep>> {
        let clock = self.clock;
        Box::pin(ClockSleep(Mutex::new(Box::pin(wait_on(clock, duration)))))
    }

    fn sleep_until(&self, deadline: Instant) -> Pin<Box<dyn Sleep>> {
        self.sleep(deadline.saturating_duration_since(self.now()))
    }

    fn now(&self) -> Instant {
        self.origin
            + self
                .clock
                .monotonic_now()
                .saturating_sub(self.origin_reading)
    }
}

/// The builder of one connection, whose HTTP/1.1 header reads wait on its own timer where the port has both an idle
/// bound and a first request bound.
fn with_first_request_timer(
    mut builder: Builder<TokioExecutor>,
    clock: &'static dyn Clock,
    transport: &Transport,
    requested: Arc<AtomicBool>,
) -> Builder<TokioExecutor> {
    if let (Some(_idle), Some(first)) = (transport.http1_idle_bound, transport.first_request_bound)
    {
        let _http1 = builder.http1().timer(FirstRequestTimer {
            timer: ClockTimer::new(clock),
            first,
            requested,
        });
    }
    builder
}

/// The timer of the HTTP/1.1 reads of one connection: until a request has reached the service, no wait is shorter
/// than the bound of the first request, so the idle bound that hyper reads a header with is the gap between two
/// requests and never the bound of a first request whose header is incomplete.
struct FirstRequestTimer {
    timer: ClockTimer,
    first: Duration,
    requested: Arc<AtomicBool>,
}

impl FirstRequestTimer {
    fn waiting(&self, duration: Duration) -> Duration {
        if self.requested.load(Ordering::Acquire) {
            duration
        } else {
            duration.max(self.first)
        }
    }
}

impl Timer for FirstRequestTimer {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Sleep>> {
        self.timer.sleep(self.waiting(duration))
    }

    fn sleep_until(&self, deadline: Instant) -> Pin<Box<dyn Sleep>> {
        self.sleep(deadline.saturating_duration_since(self.now()))
    }

    fn now(&self) -> Instant {
        self.timer.now()
    }
}

/// A wait on the clock, which hyper asks to be `Sync`.
struct ClockSleep(Mutex<Pin<Box<dyn Future<Output = ()> + Send>>>);

impl Future for ClockSleep {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let wait = self
            .get_mut()
            .0
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        wait.as_mut().poll(cx)
    }
}

impl Sleep for ClockSleep {}

#[cfg(test)]
#[path = "serving_test.rs"]
mod serving_test;
