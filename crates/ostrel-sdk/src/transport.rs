//! How the sdk reaches a gateway over the network: one connection the Gateway service is called on, and the
//! HTTP request a token is asked for with.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::task::{Context, Poll};
use std::time::Duration;

use futures_core::Stream;
use ostrel_gateway_proto::ostrel::gateway::v1::gateway_client::GatewayClient;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttachClientFrame, AttachHeader, CancelRequest, Detach, GetCallRequest, InvokeClientFrame,
    SessionClientFrame, attach_client_frame, invoke_client_frame,
};
use rustls::pki_types::pem::PemObject as _;
use tokio::sync::mpsc::{Receiver, UnboundedReceiver, channel, unbounded_channel};
use tonic::metadata::MetadataValue;
use tonic::{Request, Status};

use crate::bounds::Bounds;
use crate::channel::{Dialer, Generation, OwnedChannel, Runner, client_config};
use crate::client::{
    BROADCAST_CAPABILITIES, CAPABILITIES, RESPONDER_CAPABILITIES, SDK_NAME, SDK_VERSION,
    STREAM_CAPABILITIES,
};
use crate::config::Endpoint;
use crate::conversation::Conversation;
use crate::gateway::{Following, GatewayRpcs, Link, SessionStream, StreamLink, Streaming};
use crate::time::{Time, waits};
use crate::token::{
    AccessToken, AskForToken, EndpointAnswer, ReadFile, TokenError, TokenForm, TokenSource,
};

/// How many detaches of one call stream fit in its channel; a caller detaches once.
const DETACHES: usize = 1;
/// How many frames a responder's session holds that the connection has not carried yet. A responder writes
/// a few frames a heartbeat, so a node that lets this many pile up has stopped reading.
const SESSION_FRAMES: usize = 256;
/// How long one request to the token endpoint may take. A responder's session goes on serving while one is
/// outstanding, and a caller's rpc waits for it, so an endpoint that never answers must end as unreachable.
pub(crate) const TOKEN_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

const AUTHORIZATION: &str = "authorization";
const SDK: &str = "ostrel-sdk";
const CAPABILITIES_OF_SDK: &str = "ostrel-capabilities";

/// Why a client cannot be connected to its gateway.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConnectError {
    #[error("`{endpoint}` is no address this sdk can connect to")]
    EndpointUnusable { endpoint: Endpoint },
    #[error(
        "cannot read the certificate authority in `{}`: {}",
        path.display(),
        io::Error::from(*kind)
    )]
    AuthorityUnreadable { path: PathBuf, kind: io::ErrorKind },
    #[error("the certificate authority in `{}` cannot verify a gateway", path.display())]
    AuthorityUnusable { path: PathBuf },
}

/// One connection pool to a gateway listener. It connects when the first rpc needs it and reconnects by
/// itself, so a caller whose node went away reaches the next one the listener's address resolves to.
///
/// Where the endpoint is verified against a named authority, the file of that authority is read again every
/// [`AUTHORITY_RELOAD_INTERVAL`] on the client's time: the rpcs that start after a change are made over a
/// channel that trusts the new authority, and a file that cannot be used leaves the authority in use.
#[derive(Debug)]
pub(crate) struct Connection {
    current: Arc<Current>,
    authority: Option<PathBuf>,
}

impl fmt::Debug for Current {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Current").finish_non_exhaustive()
    }
}

/// The channel the rpcs of a connection start on, which a reload of the authority replaces. The lock is held
/// only to clone a channel.
struct Current {
    parts: RwLock<Parts>,
    /// The largest message a stub of this connection decodes.
    decoding_limit: usize,
    /// What the authority file held when the channel in use was made.
    loaded: Mutex<Vec<u8>>,
    /// How many times a reload replaced the channel.
    #[cfg(test)]
    swaps: std::sync::atomic::AtomicUsize,
}

#[derive(Clone)]
struct Parts {
    shared: OwnedChannel,
    dialer: Dialer,
}

/// How long one attempt to connect to a node may take before it fails, so that a node that never answers the
/// connection's first packet cannot hold every rpc of a client for as long as the system's own timeout.
#[cfg(test)]
pub(crate) const CONNECT_TIMEOUT: Duration = Bounds::DEFAULT_CONNECT;

/// How often a client that verifies its gateway against a named authority reads the file of that authority
/// again.
pub(crate) const AUTHORITY_RELOAD_INTERVAL: Duration = Duration::from_secs(30);

impl Current {
    fn parts(&self) -> Parts {
        self.parts
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[cfg(test)]
    fn connect_bound(&self) -> Duration {
        self.parts().dialer.connect_bound()
    }

    /// Gives the connection the rpcs share up: the rpcs that start from now on make a new one, to whatever node
    /// the endpoint resolves to then.
    fn abandon_connection(&self, failed: Option<Generation>) {
        self.parts().shared.give_up(failed);
    }

    fn channel(&self) -> OwnedChannel {
        self.parts().shared
    }

    #[cfg(any(test, feature = "test-hooks"))]
    fn call_after_dials(&self, hook: crate::test_hooks::AfterDial) {
        let dialer = self.parts().dialer.calling_after_dial(hook);
        *self.parts.write().unwrap_or_else(PoisonError::into_inner) = Parts {
            shared: OwnedChannel::new(dialer.clone()),
            dialer,
        };
    }

    /// Reads the authority file again and, if it holds something new that can be used, makes the rpcs that
    /// start from now on over a channel that trusts it. Whether the file was refused is for the caller to say
    /// once: it answers the reason.
    async fn reload(&self, authority: &Path) -> Result<(), String> {
        let pem = read_authority(authority)
            .await
            .map_err(|error| error.to_string())?;
        if *self.loaded.lock().unwrap_or_else(PoisonError::into_inner) == pem {
            return Ok(());
        }
        let config = client_config(Some(&pem)).map_err(|error| {
            format!(
                "the certificate authority in `{}` cannot verify a gateway: {error}",
                authority.display()
            )
        })?;
        let dialer = self.parts().dialer.trusting(config);
        let replacement = Parts {
            shared: OwnedChannel::new(dialer.clone()),
            dialer,
        };
        *self.parts.write().unwrap_or_else(PoisonError::into_inner) = replacement;
        *self.loaded.lock().unwrap_or_else(PoisonError::into_inner) = pem;
        #[cfg(test)]
        self.swaps.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        tracing::info!(authority = %authority.display(), "the certificate authority of the gateway channel was reloaded");
        Ok(())
    }
}

impl Connection {
    /// The connection to `endpoint`, verified against `authority` when the endpoint is a TLS one and the
    /// authority was named, and against the system roots otherwise.
    #[cfg(test)]
    pub(crate) async fn to(
        endpoint: &Endpoint,
        authority: Option<&Path>,
    ) -> Result<Self, ConnectError> {
        Self::to_within(endpoint, authority, &Bounds::default(), Runner::tokio()).await
    }

    /// [`Connection::to`], waiting and decoding as `bounds` say, with its connections driven by `runner`.
    pub(crate) async fn to_within(
        endpoint: &Endpoint,
        authority: Option<&Path>,
        bounds: &Bounds,
        runner: Runner,
    ) -> Result<Self, ConnectError> {
        let unusable = || ConnectError::EndpointUnusable {
            endpoint: endpoint.clone(),
        };
        let mut loaded = Vec::new();
        let mut named = None;
        let mut config = None;
        if endpoint.is_tls() {
            let (tls, pem) = tls(endpoint, authority).await?;
            config = Some(tls);
            if let Some(pem) = pem {
                loaded = pem;
                named = authority.map(Path::to_path_buf);
            }
        }
        let dialer = Dialer::new(endpoint, config, bounds.connect, runner)
            .map_err(|_unusable| unusable())?;
        Ok(Self {
            current: Arc::new(Current {
                decoding_limit: bounds.max_decoding_message_bytes,
                parts: RwLock::new(Parts {
                    shared: OwnedChannel::new(dialer.clone()),
                    dialer,
                }),
                loaded: Mutex::new(loaded),
                #[cfg(test)]
                swaps: std::sync::atomic::AtomicUsize::new(0),
            }),
            authority: named,
        })
    }

    #[cfg(test)]
    pub(crate) fn connect_bound(&self) -> Duration {
        self.current.connect_bound()
    }

    /// [`Connection::to_within`], with `hook` run after each connection it dials and before the request that
    /// needed it is written.
    #[cfg(any(test, feature = "test-hooks"))]
    pub(crate) async fn to_within_hooked(
        endpoint: &Endpoint,
        authority: Option<&Path>,
        bounds: &Bounds,
        runner: Runner,
        hook: crate::test_hooks::AfterDial,
    ) -> Result<Self, ConnectError> {
        let connection = Self::to_within(endpoint, authority, bounds, runner).await?;
        connection.current.call_after_dials(hook);
        Ok(connection)
    }

    /// Reads the authority again every [`AUTHORITY_RELOAD_INTERVAL`] for as long as the rpcs live.
    fn reload_authority(&self, time: &Time) {
        let Some(authority) = self.authority.clone() else {
            return;
        };
        let current = Arc::downgrade(&self.current);
        let time = time.clone();
        drop(tokio::spawn(async move {
            let mut refused = None;
            loop {
                time.sleep(waits::AUTHORITY_RELOAD, AUTHORITY_RELOAD_INTERVAL)
                    .await;
                let Some(current) = current.upgrade() else {
                    return;
                };
                match current.reload(&authority).await {
                    Ok(()) => refused = None,
                    Err(reason) => {
                        if refused.as_ref() != Some(&reason) {
                            tracing::warn!(%reason, "the certificate authority of the gateway channel could not be reloaded; the one in use stays");
                            refused = Some(reason);
                        }
                    }
                }
            }
        }));
    }

    /// The rpcs of the Gateway service over this connection. Each carries the caller's access token, the sdk
    /// it comes from and the optional features it uses, which a gateway listener asks of every rpc.
    pub(crate) fn rpcs(self, time: &Time) -> GatewayRpcs {
        self.reload_authority(time);
        let (invoke_time, attach_time) = (time.clone(), time.clone());
        let invoking = Arc::clone(&self.current);
        let attaching = Arc::clone(&self.current);
        let streaming = Arc::clone(&self.current);
        let cancelling = Arc::clone(&self.current);
        let sessioning = Arc::clone(&self.current);
        let reading = Arc::clone(&self.current);
        let abandoning = self.current;
        GatewayRpcs {
            invoke: Arc::new(move |header, token, following, link| {
                let time = invoke_time.clone();
                let current = Arc::clone(&invoking);
                Box::pin(async move {
                    let parts = current.parts();
                    let mut client = gateway_client(
                        match link {
                            Link::Shared => parts.shared,
                            Link::Fresh => parts.shared.fresh(),
                        },
                        current.decoding_limit,
                    );
                    let (detach, signals) = channel(DETACHES);
                    let frames = ClientFrames::new(
                        invoke_frame(invoke_client_frame::Frame::Header(header)),
                        invoke_frame(invoke_client_frame::Frame::Detach(Detach {})),
                        signals,
                    );
                    let answer = client
                        .invoke(identified(frames, &token, capabilities_of(following))?)
                        .await?;
                    Ok(Conversation::new(
                        Box::pin(answer.into_inner()),
                        detach,
                        time,
                    ))
                })
            }),
            stream: streaming_rpc(streaming),
            attach: Arc::new(move |header: AttachHeader, token, following| {
                let time = attach_time.clone();
                let mut client = gateway_client(attaching.channel(), attaching.decoding_limit);
                Box::pin(async move {
                    let (detach, signals) = channel(DETACHES);
                    let frames = ClientFrames::new(
                        attach_frame(attach_client_frame::Frame::Header(header)),
                        attach_frame(attach_client_frame::Frame::Detach(Detach {})),
                        signals,
                    );
                    let answer = client
                        .attach(identified(frames, &token, capabilities_of(following))?)
                        .await?;
                    Ok(Conversation::new(
                        Box::pin(answer.into_inner()),
                        detach,
                        time,
                    ))
                })
            }),
            cancel: Arc::new(move |request: CancelRequest, token| {
                let mut client = gateway_client(cancelling.channel(), cancelling.decoding_limit);
                Box::pin(async move {
                    let answer = client
                        .cancel(identified(request, &token, CAPABILITIES)?)
                        .await?;
                    answer
                        .into_inner()
                        .status
                        .ok_or_else(|| Status::internal("a cancel answered no call status"))
                })
            }),
            call_status: Arc::new(move |request: GetCallRequest, token| {
                let mut client = gateway_client(reading.channel(), reading.decoding_limit);
                Box::pin(async move {
                    let answer = client
                        .get_call(identified(request, &token, CAPABILITIES)?)
                        .await?;
                    Ok(answer.into_inner())
                })
            }),
            abandon: Arc::new(move |failed| abandoning.abandon_connection(failed)),
            session: Arc::new(move |hello, token| {
                let mut client = gateway_client(sessioning.channel(), sessioning.decoding_limit);
                Box::pin(async move {
                    let (outgoing, frames) = channel(SESSION_FRAMES);
                    let capabilities = RESPONDER_CAPABILITIES.join(",");
                    let answer = client
                        .session(identified(
                            Outgoing {
                                opening: Some(hello),
                                frames,
                            },
                            &token,
                            &capabilities,
                        )?)
                        .await?;
                    Ok(SessionStream::new(outgoing, Box::pin(answer.into_inner())))
                })
            }),
        }
    }
}

/// A stub of the Gateway service that decodes messages up to `limit` bytes.
fn gateway_client(channel: OwnedChannel, limit: usize) -> GatewayClient<OwnedChannel> {
    GatewayClient::new(channel).max_decoding_message_size(limit)
}

/// The rpc that opens the `Invoke` stream of a streaming call, over the channel in use when it starts.
fn streaming_rpc(current: Arc<Current>) -> Streaming {
    Arc::new(move |header, token| {
        let mut client = gateway_client(current.channel(), current.decoding_limit);
        Box::pin(async move {
            let (up, frames) = unbounded_channel();
            let request = UpFrames {
                opening: Some(invoke_frame(invoke_client_frame::Frame::Header(header))),
                frames,
            };
            let answer = client
                .invoke(identified(request, &token, STREAM_CAPABILITIES)?)
                .await?;
            Ok(StreamLink {
                frames: Box::pin(answer.into_inner()),
                up,
            })
        })
    })
}

/// What an rpc that opens a call's stream lists as the features the caller uses.
fn capabilities_of(following: Following) -> &'static str {
    match following {
        Following::Result => CAPABILITIES,
        Following::Branches => BROADCAST_CAPABILITIES,
    }
}

fn invoke_frame(frame: invoke_client_frame::Frame) -> InvokeClientFrame {
    InvokeClientFrame { frame: Some(frame) }
}

fn attach_frame(frame: attach_client_frame::Frame) -> AttachClientFrame {
    AttachClientFrame { frame: Some(frame) }
}

/// The roots a TLS gateway's certificate is verified against, and what the authority file held when they were
/// made, which is nothing for the system roots.
async fn tls(
    endpoint: &Endpoint,
    authority: Option<&Path>,
) -> Result<(Arc<rustls::ClientConfig>, Option<Vec<u8>>), ConnectError> {
    let Some(path) = authority else {
        let config = client_config(None).map_err(|error| {
            tracing::debug!(%error, "the system roots cannot verify a gateway");
            ConnectError::EndpointUnusable {
                endpoint: endpoint.clone(),
            }
        })?;
        return Ok((config, None));
    };
    let pem = read_authority(path).await?;
    let config =
        client_config(Some(&pem)).map_err(|_unusable| ConnectError::AuthorityUnusable {
            path: path.to_path_buf(),
        })?;
    Ok((config, Some(pem)))
}

async fn read_authority(path: &Path) -> Result<Vec<u8>, ConnectError> {
    let pem = tokio::fs::read(path)
        .await
        .map_err(|error| ConnectError::AuthorityUnreadable {
            path: path.to_path_buf(),
            kind: error.kind(),
        })?;
    let certificates = rustls::pki_types::CertificateDer::pem_slice_iter(&pem)
        .filter_map(Result::ok)
        .count();
    if certificates == 0 {
        return Err(ConnectError::AuthorityUnusable {
            path: path.to_path_buf(),
        });
    }
    Ok(pem)
}

/// The request of one rpc, naming the caller's token, the sdk and the features it uses.
fn identified<T>(
    message: T,
    token: &AccessToken,
    capabilities: &str,
) -> Result<Request<T>, Status> {
    let mut request = Request::new(message);
    let metadata = request.metadata_mut();
    metadata.insert(AUTHORIZATION, value(&format!("Bearer {}", token.expose()))?);
    metadata.insert(SDK, value(&format!("{SDK_NAME}/{SDK_VERSION}"))?);
    metadata.insert(CAPABILITIES_OF_SDK, value(capabilities)?);
    Ok(request)
}

/// A metadata value, or the refusal of an rpc whose token holds bytes no header may carry.
fn value(text: &str) -> Result<MetadataValue<tonic::metadata::Ascii>, Status> {
    MetadataValue::try_from(text)
        .map_err(|_not_a_value| Status::invalid_argument("the access token is no metadata value"))
}

/// The frames a responder writes to its session, as the stream the connection carries: its `Hello` first,
/// since a node reads it before it answers the rpc, and then whatever the responder writes.
struct Outgoing {
    opening: Option<SessionClientFrame>,
    frames: Receiver<SessionClientFrame>,
}

impl Stream for Outgoing {
    type Item = SessionClientFrame;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let outgoing = self.get_mut();
        if let Some(hello) = outgoing.opening.take() {
            return Poll::Ready(Some(hello));
        }
        outgoing.frames.poll_recv(context)
    }
}

/// The frames a caller writes to the `Invoke` stream of a streaming call: its header first, then whatever the
/// caller writes. The stream ends when the caller drops every writer of it.
struct UpFrames {
    opening: Option<InvokeClientFrame>,
    frames: UnboundedReceiver<InvokeClientFrame>,
}

impl Stream for UpFrames {
    type Item = InvokeClientFrame;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let up = self.get_mut();
        if let Some(header) = up.opening.take() {
            return Poll::Ready(Some(header));
        }
        up.frames.poll_recv(context)
    }
}

/// The client frames of one call stream: the frame that opens it, then its detach frame once the caller
/// stops waiting, which closes the stream.
struct ClientFrames<F> {
    opening: Option<F>,
    detaching: Option<F>,
    signals: Receiver<()>,
}

impl<F> ClientFrames<F> {
    fn new(opening: F, detaching: F, signals: Receiver<()>) -> Self {
        Self {
            opening: Some(opening),
            detaching: Some(detaching),
            signals,
        }
    }
}

impl<F: Unpin> Stream for ClientFrames<F> {
    type Item = F;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let frames = self.get_mut();
        if let Some(opening) = frames.opening.take() {
            return Poll::Ready(Some(opening));
        }
        match frames.signals.poll_recv(context) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Some(())) => Poll::Ready(frames.detaching.take()),
            Poll::Ready(None) => Poll::Ready(None),
        }
    }
}

/// Where the access tokens of a client configured for `endpoint` come from: its projected assertion file and
/// one HTTP request per grant.
#[cfg(test)]
pub(crate) fn token_source(endpoint: &Endpoint) -> TokenSource {
    token_source_on(endpoint, Time::runtime())
}

/// As [`token_source`], with the bound of each request measured by `time`.
#[cfg(test)]
pub(crate) fn token_source_on(endpoint: &Endpoint, time: Time) -> TokenSource {
    token_source_trusting(endpoint, None, time)
}

/// As [`token_source_on`], for a TLS token endpoint whose certificate is verified against the authority in the
/// file `authority`, which replaces the system roots, as it does for the gateway.
pub(crate) fn token_source_trusting(
    endpoint: &Endpoint,
    authority: Option<&Path>,
    time: Time,
) -> TokenSource {
    TokenSource {
        read_file: read_file(),
        ask: ask_endpoint(endpoint, authority, time),
    }
}

fn read_file() -> ReadFile {
    Arc::new(|path: PathBuf| Box::pin(async move { tokio::fs::read(path).await }))
}

fn ask_endpoint(endpoint: &Endpoint, authority: Option<&Path>, time: Time) -> AskForToken {
    let endpoint = endpoint.as_str().to_owned();
    let authority = authority.map(Path::to_path_buf);
    Arc::new(move |form: TokenForm| {
        let (endpoint, authority, time) = (endpoint.clone(), authority.clone(), time.clone());
        Box::pin(async move {
            time.timeout(
                waits::TOKEN_REQUEST,
                TOKEN_REQUEST_TIMEOUT,
                post(&endpoint, authority.as_deref(), &form),
            )
            .await
            .unwrap_or_else(|_elapsed| {
                Err(TokenError::endpoint_unreachable(
                    "the request was not answered in time",
                ))
            })
        })
    })
}

async fn post(
    endpoint: &str,
    authority: Option<&Path>,
    form: &TokenForm,
) -> Result<EndpointAnswer, TokenError> {
    let mut client = reqwest::Client::builder();
    if let Some(path) = authority {
        let pem = tokio::fs::read(path)
            .await
            .map_err(TokenError::endpoint_unreachable)?;
        let root =
            reqwest::Certificate::from_pem(&pem).map_err(TokenError::endpoint_unreachable)?;
        client = client
            .tls_built_in_root_certs(false)
            .add_root_certificate(root);
    }
    let client = client.build().map_err(TokenError::endpoint_unreachable)?;
    let answer = client
        .post(endpoint)
        .form(form.fields())
        .send()
        .await
        .map_err(TokenError::endpoint_unreachable)?;
    let status = answer.status().as_u16();
    let body = answer
        .bytes()
        .await
        .map_err(TokenError::endpoint_unreachable)?;
    Ok(EndpointAnswer {
        status,
        body: body.to_vec(),
    })
}

#[cfg(test)]
#[path = "transport_test.rs"]
mod transport_test;

#[cfg(test)]
#[path = "transport_tls_test.rs"]
mod transport_tls_test;
