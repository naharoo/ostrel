//! The connection under the Gateway stubs, which the sdk owns so that it can tell a request that never left it.

use std::error::Error;
use std::future::Future;
use std::pin::Pin;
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

/// One HTTP/2 connection to a node, as the requests of the stubs are sent on it.
pub(crate) type Sender = SendRequest<tonic::body::Body>;

type Driven = Pin<Box<dyn Future<Output = ()> + Send>>;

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
#[derive(Debug, thiserror::Error)]
#[error("the request was never written: {message}")]
pub(crate) struct Unwritten {
    message: String,
    #[source]
    cause: Option<Box<dyn Error + Send + Sync>>,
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
            cause: Some(Box::new(cause)),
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
    match authority {
        Some(pem) => {
            let certificates = CertificateDer::pem_slice_iter(pem).filter_map(Result::ok);
            let (added, _ignored) = roots.add_parsable_certificates(certificates);
            if added == 0 {
                return Err(TlsUnusable(
                    "it holds no certificate that can verify a gateway".to_owned(),
                ));
            }
        }
        None => {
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
        })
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
    pub(crate) async fn dial(&self) -> Result<Sender, Unwritten> {
        tokio::time::timeout(self.connect, self.connected())
            .await
            .unwrap_or_else(|_elapsed| {
                Err(Unwritten::because(
                    "the node did not answer within the bound of a connection attempt, which is no time to wait longer",
                ))
            })
    }

    async fn connected(&self) -> Result<Sender, Unwritten> {
        let tcp = TcpStream::connect((self.target.host.as_str(), self.target.port))
            .await
            .map_err(|error| Unwritten::of("the node could not be reached", error))?;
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

    async fn handshake<Io>(&self, io: Io) -> Result<Sender, Unwritten>
    where
        Io: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (sender, connection) = http2::Builder::new(self.runner.clone())
            .handshake(TokioIo::new(io))
            .await
            .map_err(|error| Unwritten::of("the HTTP/2 handshake failed", error))?;
        (self.runner.0)(Box::pin(async move {
            if let Err(error) = connection.await {
                tracing::debug!(%error, "a connection to a node ended");
            }
        }));
        Ok(sender)
    }
}

/// The one connection the requests of a client share, made when the first needs it and again after it closed.
#[derive(Clone)]
pub(crate) struct OwnedChannel {
    pool: Arc<Pool>,
}

struct Pool {
    dialer: Dialer,
    held: Mutex<Held>,
    /// Held while a connection is made, so that requests that start together wait for one dial.
    dialing: tokio::sync::Mutex<()>,
}

struct Held {
    sender: Option<Sender>,
    /// Counts the times the connection was given up, so that one made while it was is not kept.
    generation: u64,
}

impl Pool {
    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn live(&self) -> Option<Sender> {
        self.held()
            .sender
            .as_ref()
            .filter(|sender| !sender.is_closed())
            .cloned()
    }

    async fn sender(&self) -> Result<Sender, Unwritten> {
        if let Some(sender) = self.live() {
            return Ok(sender);
        }
        let _dialing = self.dialing.lock().await;
        if let Some(sender) = self.live() {
            return Ok(sender);
        }
        let generation = self.held().generation;
        let sender = self.dialer.dial().await?;
        let mut held = self.held();
        if held.generation == generation {
            held.sender = Some(sender.clone());
        }
        Ok(sender)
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
        let mut sender = self.sender().await.map_err(Unwritten::into_failure)?;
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
                held: Mutex::new(Held {
                    sender: None,
                    generation: 0,
                }),
                dialing: tokio::sync::Mutex::new(()),
            }),
        }
    }

    /// A channel to the same node on a connection of its own, so that a request sent on it is not sent on the
    /// connection that failed an earlier one.
    pub(crate) fn fresh(&self) -> Self {
        Self::new(self.pool.dialer.clone())
    }

    /// Gives the connection the requests share up: the requests that start after it make a new one, and those
    /// open on the old one go on over it.
    pub(crate) fn give_up(&self) {
        let mut held = self.pool.held();
        held.sender = None;
        held.generation += 1;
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
