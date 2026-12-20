//! A gRPC client that writes the frames of the gateway protocol itself.
//!
//! The SDK writes a well-formed conversation and nothing else. A scenario of protocol robustness needs the
//! frames the SDK cannot write: a header with fields it never sets, a second header, a responder that
//! answers what it was not asked, in any order. This client authenticates as the SDK does, opens the streams
//! with the generated types, and leaves every frame to the scenario.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_core::Stream;
use ostrel_gateway_proto::ostrel::gateway::v1::gateway_client::GatewayClient;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttachClientFrame, CallHeader, CallStatus, CancelRequest, CancelResponse, GetCallRequest,
    Hello, InvokeClientFrame, InvokeServerFrame, SessionClientFrame, SessionServerFrame,
    session_client_frame,
};
use ostrel_sdk::{RESPONDER_CAPABILITIES, SDK_NAME, SDK_VERSION};

/// The largest message a raw client decodes, which holds the largest a listener may be set to carry in a scenario.
const MAX_DECODED_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

/// What a hand-written caller lists: every optional feature of the protocol a node serves a caller, so that
/// a scenario sees each frame the node sends to one that can read it.
const CAPABILITIES: &str = "attach,broadcast,cancel_by_key,moved,progress";
use tokio::sync::{mpsc, oneshot};
use tonic::metadata::{Ascii, MetadataValue};
use tonic::transport::Channel;
use tonic::{Request, Status, Streaming};

use crate::wait::{GRACE, Stalled, bounded};

/// How many frames a stream holds that the connection has not carried yet.
const FRAMES: usize = 64;
/// How long a request to the token endpoint may take: the failure bound of every wait of the harness.
const TOKEN_REQUEST_TIMEOUT: Duration = GRACE;
/// The deadline of a call the helper writes a header for.
const CALL_TIMEOUT: Duration = crate::wait::CALL_TIMEOUT_NO_DELAY_REACHES;
/// What the node is told the client speaks.
const PROTOCOL: &str = "ostrel.gateway.v1";
const WAITED_FOR_A_FRAME: &str = "the next frame of the stream";
const WAITED_FOR_THE_END: &str = "the frame that ends the stream";

/// Why a raw client could not be made, or a frame could not be written or read.
#[derive(Debug, thiserror::Error)]
pub enum RawError {
    #[error("`{0}` is no endpoint")]
    Endpoint(String),
    #[error("the token endpoint cannot be reached: {0}")]
    TokenUnreachable(String),
    #[error("the token endpoint answered {status}: {body}")]
    TokenRefused { status: u16, body: String },
    #[error("the token endpoint's answer holds no token: {0}")]
    TokenUnreadable(String),
    #[error("the token is no metadata value")]
    TokenNotMetadata,
    #[error("the gateway answered {0}")]
    Status(#[source] Status),
    #[error(transparent)]
    Stalled(#[from] Stalled),
    #[error("the stream is closed")]
    Closed,
    #[error("the node answered a frame or ended the stream where a refusal was expected")]
    NotRefused,
}

/// A connection to a gateway listener and the access token every rpc of it carries.
#[derive(Debug, Clone)]
pub struct RawClient {
    channel: Channel,
    token: String,
    bearer: Option<MetadataValue<Ascii>>,
}

impl RawClient {
    /// A client authenticated as `client_id`, with the access token the endpoint's token endpoint grants for
    /// its secret.
    pub async fn connect(endpoint: &str, client_id: &str, secret: &str) -> Result<Self, RawError> {
        let token = grant(endpoint, client_id, secret).await?;
        Self::with_token(endpoint, &token)
    }

    /// A client that presents `token`, whichever token it is: a scenario that sends one the node must refuse.
    pub fn with_token(endpoint: &str, token: &str) -> Result<Self, RawError> {
        let channel = tonic::transport::Endpoint::from_shared(endpoint.to_owned())
            .map_err(|_unparsable| RawError::Endpoint(endpoint.to_owned()))?;
        let bearer = MetadataValue::try_from(format!("Bearer {token}"))
            .map_err(|_unwritable| RawError::TokenNotMetadata)?;
        Ok(Self {
            channel: channel.connect_lazy(),
            token: token.to_owned(),
            bearer: Some(bearer),
        })
    }

    /// A client that sends no `authorization` at all: a caller that holds no client token, which a listener
    /// that requires no client auth serves by the user token of the call's header.
    pub fn without_credentials(endpoint: &str) -> Result<Self, RawError> {
        let channel = tonic::transport::Endpoint::from_shared(endpoint.to_owned())
            .map_err(|_unparsable| RawError::Endpoint(endpoint.to_owned()))?;
        Ok(Self {
            channel: channel.connect_lazy(),
            token: String::new(),
            bearer: None,
        })
    }

    /// As [`RawClient::without_credentials`], over TLS to a listener whose certificate the authority in the PEM
    /// file `authority` signed.
    pub fn without_credentials_over_tls(
        endpoint: &str,
        authority: &std::path::Path,
    ) -> Result<Self, RawError> {
        let pem = std::fs::read(authority)
            .map_err(|_unreadable| RawError::Endpoint(authority.display().to_string()))?;
        let channel = tonic::transport::Endpoint::from_shared(endpoint.to_owned())
            .and_then(|channel| {
                channel.tls_config(
                    tonic::transport::ClientTlsConfig::new()
                        .ca_certificate(tonic::transport::Certificate::from_pem(pem)),
                )
            })
            .map_err(|_unusable| RawError::Endpoint(endpoint.to_owned()))?;
        Ok(Self {
            channel: channel.connect_lazy(),
            token: String::new(),
            bearer: None,
        })
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// The caller stream of a new call. Nothing is sent until the scenario sends a frame.
    pub fn invoke(&self) -> RawStream<InvokeClientFrame, InvokeServerFrame> {
        self.open(CAPABILITIES, |mut client, request| async move {
            client.invoke(request).await
        })
    }

    /// The caller stream of a new call whose rpc lists only `capabilities`, for a caller that cannot read
    /// everything a node can send.
    pub fn invoke_listing(
        &self,
        capabilities: &str,
    ) -> RawStream<InvokeClientFrame, InvokeServerFrame> {
        self.open(capabilities, |mut client, request| async move {
            client.invoke(request).await
        })
    }

    /// The stream that joins a running call.
    pub fn attach(&self) -> RawStream<AttachClientFrame, InvokeServerFrame> {
        self.open(CAPABILITIES, |mut client, request| async move {
            client.attach(request).await
        })
    }

    /// The responder stream. The first frame a scenario sends is its `Hello`.
    pub fn session(&self) -> RawStream<SessionClientFrame, SessionServerFrame> {
        self.open(
            &RESPONDER_CAPABILITIES.join(","),
            |mut client, request| async move { client.session(request).await },
        )
    }

    /// The gateway service over this client's channel, decoding any message a node may send: the largest message
    /// of a listener is the operator's, and a scenario at a cap reads one far above the transport's default.
    fn gateway(&self) -> GatewayClient<Channel> {
        GatewayClient::new(self.channel.clone())
            .max_decoding_message_size(MAX_DECODED_MESSAGE_BYTES)
    }

    pub async fn cancel(&self, request: CancelRequest) -> Result<CancelResponse, RawError> {
        let mut client = self.gateway();
        let request = self.request(request, CAPABILITIES);
        client
            .cancel(request)
            .await
            .map(tonic::Response::into_inner)
            .map_err(RawError::Status)
    }

    pub async fn get_call(&self, request: GetCallRequest) -> Result<CallStatus, RawError> {
        let mut client = self.gateway();
        let request = self.request(request, CAPABILITIES);
        client
            .get_call(request)
            .await
            .map(tonic::Response::into_inner)
            .map_err(RawError::Status)
    }

    /// An rpc with the headers the SDK puts on every one.
    fn request<T>(&self, message: T, capabilities: &str) -> Request<T> {
        let mut request = Request::new(message);
        let metadata = request.metadata_mut();
        if let Some(bearer) = &self.bearer {
            metadata.insert("authorization", bearer.clone());
        }
        if let Ok(sdk) = MetadataValue::try_from(format!("{SDK_NAME}/{SDK_VERSION}")) {
            metadata.insert("ostrel-sdk", sdk);
        }
        if let Ok(capabilities) = MetadataValue::try_from(capabilities) {
            metadata.insert("ostrel-capabilities", capabilities);
        }
        request
    }

    fn open<Out, In, Rpc, Answer>(&self, capabilities: &str, rpc: Rpc) -> RawStream<Out, In>
    where
        Out: Send + 'static,
        In: Send + 'static,
        Rpc: FnOnce(GatewayClient<Channel>, Request<Frames<Out>>) -> Answer + Send + 'static,
        Answer: Future<Output = Result<tonic::Response<Streaming<In>>, Status>> + Send,
    {
        let (sender, receiver) = mpsc::channel(FRAMES);
        let (answer, opening) = oneshot::channel();
        let request = self.request(Frames(receiver), capabilities);
        let client = self.gateway();
        tokio::spawn(async move {
            drop(answer.send(rpc(client, request).await.map(tonic::Response::into_inner)));
        });
        RawStream::from_parts(sender, opening)
    }
}

/// The frames a scenario writes, as the request stream of the rpc.
pub(crate) struct Frames<T>(pub(crate) mpsc::Receiver<T>);

impl<T> Stream for Frames<T> {
    type Item = T;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<T>> {
        self.0.poll_recv(context)
    }
}

enum Answer<In> {
    Opening(oneshot::Receiver<Result<Streaming<In>, Status>>),
    Open(Streaming<In>),
}

/// One stream of an rpc: what a scenario writes to it, and what the node answers.
pub struct RawStream<Out, In> {
    sending: Option<mpsc::Sender<Out>>,
    answer: Answer<In>,
}

impl<Out, In> RawStream<Out, In> {
    fn from_parts(
        sending: mpsc::Sender<Out>,
        opening: oneshot::Receiver<Result<Streaming<In>, Status>>,
    ) -> Self {
        Self {
            sending: Some(sending),
            answer: Answer::Opening(opening),
        }
    }

    /// Writes `frame`, which is the first of the stream when nothing was written before.
    pub async fn send(&self, frame: Out) -> Result<(), RawError> {
        let Some(sending) = &self.sending else {
            return Err(RawError::Closed);
        };
        sending.send(frame).await.map_err(|_ended| RawError::Closed)
    }

    /// Writes `frame` to an rpc the node refuses at its headers, and answers the status it refused with.
    /// The node may refuse before the frame is written, which closes the stream under the write; the
    /// refusal is the same either way, so a write that found the stream closed is read past, and only the
    /// answer decides.
    pub async fn refusal_after_sending(
        &mut self,
        frame: Out,
        within: Duration,
    ) -> Result<Status, RawError> {
        drop(self.send(frame).await);
        match self.next(within).await {
            Err(RawError::Status(status)) => Ok(status),
            Err(other) => Err(other),
            Ok(_answered) => Err(RawError::NotRefused),
        }
    }

    /// Ends what the scenario writes, as a client that half-closes does. The node's frames can still be read.
    pub fn close(&mut self) {
        self.sending = None;
    }

    /// The next frame the node wrote, or `None` when it ended the stream. An rpc the node refused is the
    /// status it refused with.
    pub async fn next(&mut self, within: Duration) -> Result<Option<In>, RawError> {
        bounded(WAITED_FOR_A_FRAME, within, self.read()).await?
    }

    /// As [`RawStream::next`] with no bound of its own, for a caller that bounds the whole wait: one timer then
    /// decides how long the wait takes, never two ordered against each other.
    pub async fn next_within_the_bound_of_the_caller(&mut self) -> Result<Option<In>, RawError> {
        self.read().await
    }

    /// Every frame up to and including the first one `done` accepts, or up to the end of the stream.
    pub async fn collect_until(
        &mut self,
        within: Duration,
        done: impl Fn(&In) -> bool,
    ) -> Result<Vec<In>, RawError> {
        let collecting = async {
            let mut frames = Vec::new();
            while let Some(frame) = self.read().await? {
                let last = done(&frame);
                frames.push(frame);
                if last {
                    break;
                }
            }
            Ok(frames)
        };
        bounded(WAITED_FOR_THE_END, within, collecting).await?
    }

    async fn read(&mut self) -> Result<Option<In>, RawError> {
        if let Answer::Opening(opening) = &mut self.answer {
            let opened = opening
                .await
                .map_err(|_dropped| RawError::Closed)?
                .map_err(RawError::Status)?;
            self.answer = Answer::Open(opened);
        }
        match &mut self.answer {
            Answer::Open(frames) => frames.message().await.map_err(RawError::Status),
            Answer::Opening(_opening) => Err(RawError::Closed),
        }
    }
}

/// The `Hello` frame the SDK opens a responder session with.
pub fn hello() -> SessionClientFrame {
    SessionClientFrame {
        frame: Some(session_client_frame::Frame::Hello(Hello {
            sdk: SDK_NAME.to_owned(),
            sdk_version: SDK_VERSION.to_owned(),
            protocol: PROTOCOL.to_owned(),
            capabilities: RESPONDER_CAPABILITIES
                .iter()
                .map(|capability| (*capability).to_owned())
                .collect(),
            ..Hello::default()
        })),
    }
}

/// The `Hello` of [`hello`] listing exactly `capabilities`.
pub fn hello_listing(capabilities: &[&str]) -> SessionClientFrame {
    let mut opening = hello();
    if let Some(session_client_frame::Frame::Hello(hello)) = &mut opening.frame {
        hello.capabilities = capabilities
            .iter()
            .map(|capability| (*capability).to_owned())
            .collect();
    }
    opening
}

/// A header for a call of `op` with `payload`, whose deadline is generous and which sets nothing else.
pub fn call_header(op: &str, payload: Vec<u8>) -> CallHeader {
    CallHeader {
        op: op.to_owned(),
        payload: Some(payload),
        timeout: Some(prost_types::Duration::try_from(CALL_TIMEOUT).unwrap_or_default()),
        ..CallHeader::default()
    }
}

/// The access token the token endpoint of `endpoint` grants `client_id` for its secret.
async fn grant(endpoint: &str, client_id: &str, secret: &str) -> Result<String, RawError> {
    let answer = reqwest::Client::new()
        .post(format!("{}/oauth2/token", endpoint.trim_end_matches('/')))
        .form(&[
            ("grant_type", "client_credentials"),
            ("client_id", client_id),
            ("client_secret", secret),
        ])
        .timeout(TOKEN_REQUEST_TIMEOUT)
        .send()
        .await
        .map_err(|unreachable| RawError::TokenUnreachable(unreachable.to_string()))?;
    let status = answer.status().as_u16();
    let body = answer
        .text()
        .await
        .map_err(|unreadable| RawError::TokenUnreachable(unreadable.to_string()))?;
    if status != 200 {
        return Err(RawError::TokenRefused { status, body });
    }
    let granted: serde_json::Value = serde_json::from_str(&body)
        .map_err(|unreadable| RawError::TokenUnreadable(unreadable.to_string()))?;
    granted
        .get("access_token")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| RawError::TokenUnreadable(body))
}

#[cfg(test)]
#[path = "raw_client_test.rs"]
mod raw_client_test;
