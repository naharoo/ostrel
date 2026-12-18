//! The connection under the Gateway stubs, which the sdk owns so that it can tell a request that never left it.

use std::error::Error;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use hyper::client::conn::http2::{self, SendRequest};
use hyper_util::rt::TokioIo;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::config::Endpoint;
#[cfg(any(test, feature = "test-hooks"))]
use crate::test_hooks::{AfterDial, DialedConnection};

/// One HTTP/2 connection to a node, as the requests of the stubs are sent on it.
pub(crate) type Sender = SendRequest<tonic::body::Body>;

pub(crate) type Driven = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Where the tasks that drive a connection run: the runtime's own, or, in a test, wherever the test decides.
#[derive(Clone)]
pub(crate) struct Runner(Arc<dyn Fn(Driven) + Send + Sync>);

impl Runner {
    pub(crate) fn tokio() -> Self {
        Self(Arc::new(|driven| drop(tokio::spawn(driven))))
    }

    #[cfg(test)]
    pub(crate) fn new(run: impl Fn(Driven) + Send + Sync + 'static) -> Self {
        Self(Arc::new(run))
    }
}

impl<F> hyper::rt::Executor<F> for Runner
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    fn execute(&self, task: F) {
        (self.0)(Box::pin(async move {
            drop(task.await);
        }));
    }
}

/// What failed before a byte of a request was written: the request may be sent again, on any connection, without
/// the node having run it.
#[derive(Debug, Clone)]
pub(crate) struct Unwritten {
    message: String,
    cause: Option<Arc<dyn Error + Send + Sync>>,
}

impl std::fmt::Display for Unwritten {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the request was never written: {}", self.message)
    }
}

impl Error for Unwritten {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.cause
            .as_deref()
            .map(|cause| cause as &(dyn Error + 'static))
    }
}

impl Unwritten {
    /// An `UNAVAILABLE` status that keeps the error as its source, which is how what an rpc proves is read from it:
    /// the status is that no node answered, the source is that nothing was written.
    fn into_failure(self) -> Box<dyn Error + Send + Sync> {
        let mut status = tonic::Status::unavailable(self.to_string());
        status.set_source(Arc::new(self));
        Box::new(status)
    }

    pub(crate) fn because(reason: &str) -> Self {
        Self {
            message: reason.to_owned(),
            cause: None,
        }
    }

    fn of(reason: &str, cause: impl Error + Send + Sync + 'static) -> Self {
        Self {
            message: format!("{reason}: {cause}"),
            cause: Some(Arc::new(cause)),
        }
    }
}

/// The authority a TLS gateway's certificate cannot be verified against.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(crate) struct TlsUnusable(pub(crate) String);

/// The ALPN protocol of HTTP/2, the only one a gateway speaks.
const ALPN_H2: &[u8] = b"h2";

/// The TLS configuration of a client that verifies a gateway against `authority`, a PEM file's contents, or against
/// the system roots where none is named.
pub(crate) fn client_config(authority: Option<&[u8]>) -> Result<Arc<ClientConfig>, TlsUnusable> {
    let mut roots = RootCertStore::empty();
    if let Some(pem) = authority {
        let certificates = CertificateDer::pem_slice_iter(pem).filter_map(Result::ok);
        let (added, _ignored) = roots.add_parsable_certificates(certificates);
        if added == 0 {
            return Err(TlsUnusable(
                "it holds no certificate that can verify a gateway".to_owned(),
            ));
        }
    } else {
        let system = rustls_native_certs::load_native_certs();
        if !system.errors.is_empty() {
            tracing::debug!(errors = ?system.errors, "some system root certificates could not be loaded");
        }
        roots.add_parsable_certificates(system.certs);
        if roots.is_empty() {
            return Err(TlsUnusable(
                "the system has no root certificate to verify a gateway with".to_owned(),
            ));
        }
    }
    let provider = CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| Arc::new(rustls::crypto::ring::default_provider()));
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| TlsUnusable(error.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![ALPN_H2.to_vec()];
    Ok(Arc::new(config))
}

/// An endpoint no connection can be made to.
#[derive(Debug)]
pub(crate) struct EndpointUnusable;

/// Where a dialer connects: the host and port, and the name its TLS certificate must carry.
#[derive(Clone)]
struct Target {
    host: String,
    port: u16,
    name: ServerName<'static>,
    scheme: http::uri::Scheme,
    authority: http::uri::Authority,
}

/// Makes connections to one node address.
#[derive(Clone)]
pub(crate) struct Dialer {
    target: Target,
    tls: Option<TlsConnector>,
    connect: Duration,
    runner: Runner,
    #[cfg(any(test, feature = "test-hooks"))]
    after_dial: Option<AfterDial>,
}

/// A connection just made, with what tells that it closed.
struct Dialed {
    sender: Sender,
    #[cfg(any(test, feature = "test-hooks"))]
    closed: tokio::sync::watch::Receiver<bool>,
}

impl Dialer {
    /// A dialer to `endpoint`, over TLS where `tls` is given.
    pub(crate) fn new(
        endpoint: &Endpoint,
        tls: Option<Arc<ClientConfig>>,
        connect: Duration,
        runner: Runner,
    ) -> Result<Self, EndpointUnusable> {
        let uri: http::Uri = endpoint
            .as_str()
            .parse()
            .map_err(|_no_uri| EndpointUnusable)?;
        let host = uri
            .host()
            .ok_or(EndpointUnusable)?
            .trim_matches(['[', ']'])
            .to_owned();
        let port = uri
            .port_u16()
            .unwrap_or(if endpoint.is_tls() { 443 } else { 80 });
        let name = ServerName::try_from(host.clone()).map_err(|_no_name| EndpointUnusable)?;
        let (scheme, authority) = (
            uri.scheme().cloned().ok_or(EndpointUnusable)?,
            uri.authority().cloned().ok_or(EndpointUnusable)?,
        );
        Ok(Self {
            target: Target {
                host,
                port,
                name,
                scheme,
                authority,
            },
            tls: tls.map(TlsConnector::from),
            connect,
            runner,
            #[cfg(any(test, feature = "test-hooks"))]
            after_dial: None,
        })
    }

    /// The same dialer running `hook` after each connection it makes, before the channel publishes it.
    #[cfg(any(test, feature = "test-hooks"))]
    #[must_use]
    pub(crate) fn calling_after_dial(&self, hook: AfterDial) -> Self {
        Self {
            after_dial: Some(hook),
            ..self.clone()
        }
    }

    /// The same dialer verifying a gateway by `tls` from now on.
    #[must_use]
    pub(crate) fn trusting(&self, tls: Arc<ClientConfig>) -> Self {
        Self {
            tls: Some(TlsConnector::from(tls)),
            ..self.clone()
        }
    }

    /// `request` addressed to the node as HTTP/2 needs it: the generated client names a path alone.
    fn addressed(
        &self,
        request: http::Request<tonic::body::Body>,
    ) -> Result<http::Request<tonic::body::Body>, Unwritten> {
        let (mut head, body) = request.into_parts();
        let mut uri = std::mem::take(&mut head.uri).into_parts();
        uri.scheme = Some(self.target.scheme.clone());
        uri.authority = Some(self.target.authority.clone());
        head.uri = http::Uri::from_parts(uri)
            .map_err(|error| Unwritten::of("the request names no path", error))?;
        Ok(http::Request::from_parts(head, body))
    }

    #[cfg(test)]
    pub(crate) fn connect_bound(&self) -> Duration {
        self.connect
    }

    /// A new connection to the node the endpoint resolves to now, made within the bound of a connection attempt.
    #[cfg(test)]
    pub(crate) async fn dial(&self) -> Result<Sender, Unwritten> {
        self.dialed().await.map(|dialed| dialed.sender)
    }

    async fn dialed(&self) -> Result<Dialed, Unwritten> {
        tokio::time::timeout(self.connect, self.connected())
            .await
            .unwrap_or_else(|_elapsed| {
                Err(Unwritten::because(
                    "the node did not answer within the bound of a connection attempt, which is no time to wait longer",
                ))
            })
    }

    async fn connected(&self) -> Result<Dialed, Unwritten> {
        let resolved = async {
            tokio::net::lookup_host((self.target.host.as_str(), self.target.port))
                .await
                .map(Iterator::collect)
        };
        let tcp = reach(resolved, self.connect, TcpStream::connect).await?;
        if let Err(error) = tcp.set_nodelay(true) {
            tracing::debug!(%error, "TCP_NODELAY could not be set");
        }
        let Some(tls) = &self.tls else {
            return self.handshake(tcp).await;
        };
        let secured = tls
            .connect(self.target.name.clone(), tcp)
            .await
            .map_err(|error| Unwritten::of("the TLS handshake failed", error))?;
        if secured.get_ref().1.alpn_protocol() != Some(ALPN_H2) {
            return Err(Unwritten::because("the node did not negotiate HTTP/2"));
        }
        self.handshake(secured).await
    }

    async fn handshake<Io>(&self, io: Io) -> Result<Dialed, Unwritten>
    where
        Io: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (sender, connection) = http2::Builder::new(self.runner.clone())
            .handshake(TokioIo::new(io))
            .await
            .map_err(|error| Unwritten::of("the HTTP/2 handshake failed", error))?;
        #[cfg(any(test, feature = "test-hooks"))]
        let (closing, closed) = tokio::sync::watch::channel(false);
        (self.runner.0)(Box::pin(async move {
            if let Err(error) = connection.await {
                tracing::debug!(%error, "a connection to a node ended");
            }
            #[cfg(any(test, feature = "test-hooks"))]
            closing.send_replace(true);
        }));
        Ok(Dialed {
            sender,
            #[cfg(any(test, feature = "test-hooks"))]
            closed,
        })
    }

    /// Runs the hook of the dialer, if it has one, on the connection just made, and waits for it.
    #[cfg(any(test, feature = "test-hooks"))]
    async fn after_dial(&self, dialed: &Dialed) {
        if let Some(hook) = &self.after_dial {
            hook(DialedConnection::new(dialed.closed.clone())).await;
        }
    }
}

/// Resolves a host and connects to what it resolved to, all within `bound`: the time the resolution took is not
/// there for the addresses to share.
async fn reach<T, F, Fut>(
    resolved: impl Future<Output = io::Result<Vec<SocketAddr>>>,
    bound: Duration,
    connect: F,
) -> Result<T, Unwritten>
where
    F: FnMut(SocketAddr) -> Fut,
    Fut: Future<Output = io::Result<T>>,
{
    let started = tokio::time::Instant::now();
    let addresses = resolved
        .await
        .map_err(|error| Unwritten::of("the host could not be resolved", error))?;
    connect_in_turn(addresses, bound.saturating_sub(started.elapsed()), connect).await
}

/// Connects to `addresses` in turn, and gives each the share of what is left of `bound` that its position leaves
/// it: the whole of it for the last address, half for the first of two. An address that does not answer in its
/// share, or that fails, costs the ones after it nothing but the time it took, so that one dead address of a
/// host, such as a route that is down ahead of a live one, does not use the whole bound.
async fn connect_in_turn<T, F, Fut>(
    addresses: Vec<SocketAddr>,
    bound: Duration,
    mut connect: F,
) -> Result<T, Unwritten>
where
    F: FnMut(SocketAddr) -> Fut,
    Fut: Future<Output = io::Result<T>>,
{
    let started = tokio::time::Instant::now();
    let mut last = Unwritten::because("the endpoint resolves to no address");
    for (position, address) in addresses.iter().copied().enumerate() {
        let addresses_left =
            u32::try_from(addresses.len().saturating_sub(position)).unwrap_or(u32::MAX);
        let share = bound.saturating_sub(started.elapsed()) / addresses_left;
        match tokio::time::timeout(share, connect(address)).await {
            Ok(Ok(connected)) => return Ok(connected),
            Ok(Err(error)) => last = Unwritten::of("the node could not be reached", error),
            Err(_elapsed) => {
                last = Unwritten::because(
                    "the node did not answer within its share of the bound of a connection attempt",
                );
            }
        }
    }
    Err(last)
}

/// The one connection the requests of a client share, made when the first needs it and again after it closed.
#[derive(Clone)]
pub(crate) struct OwnedChannel {
    pool: Arc<Pool>,
}

/// Which connection of a channel a request was sent on: a connection that was given up and one made after it are
/// never the same, however alike their nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Generation(u64);

impl Generation {
    /// A generation a test names, which no connection of a channel has.
    #[cfg(test)]
    pub(crate) const fn named(number: u64) -> Self {
        Self(number)
    }
}

/// The generation the next connection made by any channel is given, so that a connection of one channel is never
/// taken for one of another.
static GENERATIONS: AtomicU64 = AtomicU64::new(0);

struct Pool {
    dialer: Dialer,
    held: Mutex<Option<(Generation, Sender)>>,
    /// Held while a connection is made, so that requests that start together wait for one dial.
    dialing: tokio::sync::Mutex<()>,
    /// How many dials ended, and how the last one did if it failed: a request that waited for a dial that failed
    /// takes its failure and does not dial again, so that those that start together against a node that does not
    /// answer wait one bound between them and not one each.
    dials: Mutex<Dials>,
}

#[derive(Default)]
struct Dials {
    ended: u64,
    failed: Option<Unwritten>,
}

impl Pool {
    fn held(&self) -> MutexGuard<'_, Option<(Generation, Sender)>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn dials(&self) -> MutexGuard<'_, Dials> {
        self.dials.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn live(&self) -> Option<(Sender, Generation)> {
        self.held()
            .as_ref()
            .filter(|(_generation, sender)| !sender.is_closed())
            .map(|(generation, sender)| (sender.clone(), *generation))
    }

    async fn sender(&self) -> Result<(Sender, Generation), Unwritten> {
        if let Some(live) = self.live() {
            return Ok(live);
        }
        let _dialing = Probe::dialing();
        let seen = self.dials().ended;
        let _turn = self.dialing.lock().await;
        if let Some(live) = self.live() {
            return Ok(live);
        }
        if let Some(failure) = self.failure_after(seen) {
            return Err(failure);
        }
        match self.dialer.dialed().await {
            Ok(dialed) => {
                #[cfg(any(test, feature = "test-hooks"))]
                self.dialer.after_dial(&dialed).await;
                let generation = Generation(GENERATIONS.fetch_add(1, Ordering::SeqCst));
                *self.held() = Some((generation, dialed.sender.clone()));
                {
                    let mut dials = self.dials();
                    dials.ended += 1;
                    dials.failed = None;
                }
                Ok((dialed.sender, generation))
            }
            Err(failure) => {
                let mut dials = self.dials();
                dials.ended += 1;
                dials.failed = Some(failure.clone());
                Err(failure)
            }
        }
    }

    /// The failure of a dial that ended after `seen` dials had, if the last one failed.
    fn failure_after(&self, seen: u64) -> Option<Unwritten> {
        let dials = self.dials();
        (dials.ended > seen).then(|| dials.failed.clone()).flatten()
    }
}

tokio::task_local! {
    static PROBE: Arc<Probe>;
}

/// What the gateway learns of an rpc from the channel it runs on: whether it still waits for a connection, which
/// the bound of an attempt does not count, and which connection it was sent on, which is the one to give up if the
/// node never answers it.
#[derive(Default)]
pub(crate) struct Probe {
    dialing: AtomicUsize,
    changed: tokio::sync::Notify,
    connection: Mutex<Option<Generation>>,
}

/// An rpc that waits for a connection, until it is dropped.
pub(crate) struct Dialing(Option<Arc<Probe>>);

impl Drop for Dialing {
    fn drop(&mut self) {
        if let Some(probe) = &self.0 {
            probe.dialing.fetch_sub(1, Ordering::SeqCst);
            probe.changed.notify_waiters();
        }
    }
}

impl Probe {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// `rpc`, which reports to this probe whatever channel it runs on.
    pub(crate) async fn watching<F: Future>(self: &Arc<Self>, rpc: F) -> F::Output {
        PROBE.scope(Arc::clone(self), rpc).await
    }

    /// The probe of the rpc that is running, which an rpc outside any probe has none of.
    fn current() -> Option<Arc<Self>> {
        PROBE.try_with(Arc::clone).ok()
    }

    fn dialing() -> Dialing {
        let probe = Self::current();
        if let Some(probe) = &probe {
            probe.dialing.fetch_add(1, Ordering::SeqCst);
            probe.changed.notify_waiters();
        }
        Dialing(probe)
    }

    fn sent_on(generation: Generation) {
        if let Some(probe) = Self::current() {
            *probe
                .connection
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(generation);
        }
    }

    /// Resolves once the rpc waits for no connection: at once for one that waited for none.
    pub(crate) async fn until_connected(&self) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.dialing.load(Ordering::SeqCst) == 0 {
                return;
            }
            changed.await;
        }
    }

    /// Resolves once the rpc waits for a connection.
    #[cfg(test)]
    pub(crate) async fn until_dialing(&self) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.dialing.load(Ordering::SeqCst) > 0 {
                return;
            }
            changed.await;
        }
    }

    /// The connection the rpc was sent on, if it was sent.
    pub(crate) fn connection(&self) -> Option<Generation> {
        *self
            .connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl Pool {
    async fn send(
        &self,
        request: http::Request<tonic::body::Body>,
    ) -> Result<http::Response<hyper::body::Incoming>, Box<dyn Error + Send + Sync>> {
        let request = self
            .dialer
            .addressed(request)
            .map_err(Unwritten::into_failure)?;
        let (mut sender, generation) = self.sender().await.map_err(Unwritten::into_failure)?;
        Probe::sent_on(generation);
        sender.ready().await.map_err(|error| {
            Unwritten::of("the connection closed before the request was sent", error).into_failure()
        })?;
        match sender.try_send_request(request).await {
            Ok(response) => Ok(response),
            Err(failed) if failed.message().is_some() => Err(Unwritten::of(
                "the connection closed before the request reached it",
                failed.into_error(),
            )
            .into_failure()),
            Err(failed) => Err(failed.into_error().into()),
        }
    }
}

impl OwnedChannel {
    pub(crate) fn new(dialer: Dialer) -> Self {
        Self {
            pool: Arc::new(Pool {
                dialer,
                held: Mutex::new(None),
                dialing: tokio::sync::Mutex::new(()),
                dials: Mutex::new(Dials::default()),
            }),
        }
    }

    /// A channel to the same node on a connection of its own, so that a request sent on it is not sent on the
    /// connection that failed an earlier one.
    pub(crate) fn fresh(&self) -> Self {
        Self::new(self.pool.dialer.clone())
    }

    /// Gives up the connection the requests share, if `failed` is it or says nothing of which one failed: the
    /// requests that start after it make a new one, and those open on the old one go on over it. A connection
    /// made since `failed` was sent on is not the one that failed and is kept.
    pub(crate) fn give_up(&self, failed: Option<Generation>) {
        let mut held = self.pool.held();
        if failed.is_none_or(|failed| {
            held.as_ref()
                .is_some_and(|(generation, _sender)| *generation == failed)
        }) {
            *held = None;
        }
    }

    /// Whether the channel holds a connection that is not known to be closed.
    #[cfg(test)]
    pub(crate) fn is_connected(&self) -> bool {
        self.pool.live().is_some()
    }
}

impl tonic::codegen::Service<http::Request<tonic::body::Body>> for OwnedChannel {
    type Response = http::Response<hyper::body::Incoming>;
    type Error = Box<dyn Error + Send + Sync>;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, _context: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: http::Request<tonic::body::Body>) -> Self::Future {
        let pool = Arc::clone(&self.pool);
        Box::pin(async move { pool.send(request).await })
    }
}

#[cfg(test)]
#[path = "channel_test.rs"]
mod channel_test;
