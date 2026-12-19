use std::collections::VecDeque;
use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::bounds::Bounds;
use ostrel_gateway_proto::ostrel::gateway::v1::gateway_server::{Gateway, GatewayServer};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallStatus, CancelResponse, InvokeServerFrame, Item, Outcome, SessionClientFrame,
    SessionServerFrame, Welcome, cancel_request, invoke_server_frame, session_client_frame,
    session_server_frame,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::io::{DuplexStream, copy_bidirectional, duplex};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{Receiver, Sender, unbounded_channel};
use tokio_rustls::TlsAcceptor;
use tonic::transport::Server;
use tonic::transport::server::TcpIncoming;
use tonic::{Request, Response, Status, Streaming};

use super::*;
use crate::call::Call;
use crate::client::Client;
use crate::codes::{CallState, Executed, OutcomeCode};
use crate::config::{ClientId, ClientSecret, Config, Credentials};
use crate::conversation::Read;
use crate::gateway::Following;
use crate::outcome::{Completion, Interruption, StreamBroken};
use crate::resubmission::proves_never_written;
use crate::rpc_code::RpcCode;
use crate::test_hooks::{AfterDial, DialedConnection};
use crate::test_support::{at, responded};
use crate::token::{ClientTokens, EndpointAnswer, TokenError, TokenSource};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const OP: &str = "acme.orders.v1.Orders/Create";
const TOKEN: &str = "at-1";

/// How long a test waits for the fake node to report a frame before it fails, so that a frame lost on the way
/// ends the test with a message instead of hanging it.
const NODE_PATIENCE: Duration = Duration::from_secs(15);

/// What a test asserts about the one request its node received.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Received {
    method: String,
    authorization: String,
    sdk: String,
    capabilities: String,
    op: String,
    payload: Vec<u8>,
    call_id: String,
    reason: String,
    include_result: bool,
    hello_sdk: String,
    hello_protocol: String,
}

/// What a node's cancel answers with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cancels {
    WithStatus,
    WithoutStatus,
}

/// A node that serves the Gateway service over a real connection and records what reached it.
struct FakeNode {
    received: Arc<Mutex<VecDeque<Received>>>,
    detached: Sender<()>,
    cancels: Cancels,
    refusing_invoke: Option<tonic::Code>,
    written_after_the_header:
        Option<tokio::sync::mpsc::UnboundedSender<invoke_client_frame::Frame>>,
    ending_session_with: Option<(Status, Mutex<Option<tokio::sync::oneshot::Receiver<()>>>)>,
    /// How many bytes the response of a status read carries.
    status_payload: Option<usize>,
}

impl FakeNode {
    /// A node that answers a cancel with the call's status, as a gateway does.
    fn new() -> (Self, Receiver<()>) {
        Self::cancelling(Cancels::WithStatus)
    }

    fn cancelling(cancels: Cancels) -> (Self, Receiver<()>) {
        let (reports, reported) = channel(1);
        (
            Self {
                received: Arc::default(),
                detached: reports,
                cancels,
                refusing_invoke: None,
                written_after_the_header: None,
                ending_session_with: None,
                status_payload: None,
            },
            reported,
        )
    }

    /// A node that answers every `Invoke` with a status of `code` after it read the call's header.
    fn refusing_every_invoke(code: tonic::Code) -> Self {
        let (mut node, _detaches) = Self::new();
        node.refusing_invoke = Some(code);
        node
    }

    /// A node that ends its `Session` with `status` after its `Welcome`, once the returned sender is used.
    fn ending_a_session_with(status: Status) -> (Self, tokio::sync::oneshot::Sender<()>) {
        let (mut node, _detaches) = Self::new();
        let (release, released) = tokio::sync::oneshot::channel();
        node.ending_session_with = Some((status, Mutex::new(Some(released))));
        (node, release)
    }

    fn remember(&self, received: Received) {
        self.received
            .lock()
            .expect("the test's own requests")
            .push_back(received);
    }
}

fn metadata<T>(request: &Request<T>, method: &str) -> Received {
    let read = |name: &str| {
        request
            .metadata()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned()
    };
    Received {
        method: method.to_owned(),
        authorization: read("authorization"),
        sdk: read("ostrel-sdk"),
        capabilities: read("ostrel-capabilities"),
        ..Received::default()
    }
}

fn ok_status() -> CallStatus {
    CallStatus {
        call_id: CALL.to_owned(),
        op: OP.to_owned(),
        state: CallState::Completed.into(),
        cancel_requested: true,
        outcome: Some(Outcome {
            code: OutcomeCode::Ok.into(),
            executed: Executed::Yes.into(),
            attempts: 1,
            ..Outcome::default()
        }),
        payload: b"the response".to_vec(),
        ..CallStatus::default()
    }
}

type ServerFrameStream = Pin<Box<dyn Stream<Item = Result<InvokeServerFrame, Status>> + Send>>;

#[tonic::async_trait]
impl Gateway for FakeNode {
    type InvokeStream = ServerFrameStream;
    type AttachStream = ServerFrameStream;
    type SessionStream = Pin<Box<dyn Stream<Item = Result<SessionServerFrame, Status>> + Send>>;

    async fn invoke(
        &self,
        request: Request<Streaming<InvokeClientFrame>>,
    ) -> Result<Response<Self::InvokeStream>, Status> {
        let mut received = metadata(&request, "Invoke");
        let mut frames = request.into_inner();
        if let Some(first) = frames.message().await?
            && let Some(invoke_client_frame::Frame::Header(header)) = first.frame
        {
            received.op = header.op;
            received.payload = header.payload.unwrap_or_default();
        }
        self.remember(received);
        if let Some(code) = self.refusing_invoke {
            return Err(Status::new(code, "the node answered this status"));
        }
        let detached = self.detached.clone();
        let written = self.written_after_the_header.clone();
        let (closed, open_until_detached) = tokio::sync::oneshot::channel();
        tokio::spawn(async move { watch_for_a_detach(frames, detached, written, closed).await });
        Ok(Response::new(Box::pin(
            answering(vec![accepted_frame(), responded(b"the response")])
                .open_until(open_until_detached),
        )))
    }

    async fn attach(
        &self,
        request: Request<Streaming<AttachClientFrame>>,
    ) -> Result<Response<Self::AttachStream>, Status> {
        let mut received = metadata(&request, "Attach");
        let mut frames = request.into_inner();
        if let Some(first) = frames.message().await?
            && let Some(attach_client_frame::Frame::Header(header)) = first.frame
        {
            received.call_id = header.call_id;
        }
        self.remember(received);
        Ok(Response::new(Box::pin(answering(vec![
            accepted_frame(),
            responded(b"the response"),
        ]))))
    }

    async fn cancel(
        &self,
        request: Request<CancelRequest>,
    ) -> Result<Response<CancelResponse>, Status> {
        let mut received = metadata(&request, "Cancel");
        let cancel = request.into_inner();
        received.reason = cancel.reason;
        if let Some(cancel_request::Selector::CallId(call_id)) = cancel.selector {
            received.call_id = call_id;
        }
        self.remember(received);
        Ok(Response::new(CancelResponse {
            status: match self.cancels {
                Cancels::WithStatus => Some(ok_status()),
                Cancels::WithoutStatus => None,
            },
        }))
    }

    async fn get_call(
        &self,
        request: Request<GetCallRequest>,
    ) -> Result<Response<CallStatus>, Status> {
        let mut received = metadata(&request, "GetCall");
        let read = request.into_inner();
        received.call_id = read.call_id;
        received.include_result = read.include_result;
        self.remember(received);
        let mut status = ok_status();
        if let Some(size) = self.status_payload {
            status.payload = vec![7; size];
        }
        Ok(Response::new(status))
    }

    async fn session(
        &self,
        request: Request<Streaming<SessionClientFrame>>,
    ) -> Result<Response<Self::SessionStream>, Status> {
        let mut received = metadata(&request, "Session");
        let mut frames = request.into_inner();
        if let Some(first) = frames.message().await?
            && let Some(session_client_frame::Frame::Hello(hello)) = first.frame
        {
            received.hello_sdk = hello.sdk;
            received.hello_protocol = hello.protocol;
        }
        self.remember(received);
        Ok(Response::new(Box::pin(AnsweringSession {
            frames: [SessionServerFrame {
                frame: Some(session_server_frame::Frame::Welcome(Welcome {
                    session_id: "session-1".to_owned(),
                    ..Welcome::default()
                })),
            }]
            .into(),
            then: self.ending_session_with.as_ref().map(|(status, released)| {
                (
                    status.clone(),
                    released
                        .lock()
                        .expect("the test's own gate")
                        .take()
                        .expect("one session is opened"),
                )
            }),
        })))
    }
}

fn accepted_frame() -> invoke_server_frame::Frame {
    crate::test_support::accepted(
        CALL.parse().expect("the test's own call id"),
        at(1_800_000_030),
    )
}

fn answering(frames: Vec<invoke_server_frame::Frame>) -> Answering {
    Answering {
        frames: frames
            .into_iter()
            .map(|frame| InvokeServerFrame { frame: Some(frame) })
            .collect(),
        open_until: None,
    }
}

struct AnsweringSession {
    frames: VecDeque<SessionServerFrame>,
    then: Option<(Status, tokio::sync::oneshot::Receiver<()>)>,
}

impl Stream for AnsweringSession {
    type Item = Result<SessionServerFrame, Status>;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let answering = self.get_mut();
        if let Some(frame) = answering.frames.pop_front() {
            return Poll::Ready(Some(Ok(frame)));
        }
        let Some((_status, released)) = answering.then.as_mut() else {
            return Poll::Ready(None);
        };
        match Pin::new(released).poll(context) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(_released_or_gone) => {
                Poll::Ready(answering.then.take().map(|(status, _gate)| Err(status)))
            }
        }
    }
}

/// The frames a node answers with. Like a gateway, a stream given an `open_until` stays open after its last
/// frame until that completes.
struct Answering {
    frames: VecDeque<InvokeServerFrame>,
    open_until: Option<tokio::sync::oneshot::Receiver<()>>,
}

impl Answering {
    fn open_until(mut self, until: tokio::sync::oneshot::Receiver<()>) -> Self {
        self.open_until = Some(until);
        self
    }
}

impl Stream for Answering {
    type Item = Result<InvokeServerFrame, Status>;

    fn poll_next(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let answering = self.get_mut();
        if let Some(frame) = answering.frames.pop_front() {
            return Poll::Ready(Some(Ok(frame)));
        }
        match answering.open_until.as_mut() {
            Some(until) => Pin::new(until).poll(context).map(|_closed| None),
            None => Poll::Ready(None),
        }
    }
}

/// Reports the detach a caller sent on a call stream, which is the last frame that stream carries.
async fn watch_for_a_detach(
    mut frames: Streaming<InvokeClientFrame>,
    detached: Sender<()>,
    written: Option<tokio::sync::mpsc::UnboundedSender<invoke_client_frame::Frame>>,
    closed: tokio::sync::oneshot::Sender<()>,
) {
    while let Ok(Some(frame)) = frames.message().await {
        if let (Some(written), Some(frame)) = (&written, frame.frame.clone()) {
            let _reported = written.send(frame);
        }
        if matches!(frame.frame, Some(invoke_client_frame::Frame::Detach(_))) {
            let _reported = detached.send(()).await;
            break;
        }
    }
    let _closed = closed.send(());
}

/// Serves one node on a port of its own and answers the connection a client reaches it over.
async fn served(node: FakeNode) -> (Arc<Mutex<VecDeque<Received>>>, SocketAddr) {
    let received = Arc::clone(&node.received);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the test's own port");
    let address = listener.local_addr().expect("the test's own address");
    tokio::spawn(async move {
        let _served = Server::builder()
            .add_service(GatewayServer::new(node))
            .serve_with_incoming(TcpIncoming::from(listener))
            .await;
    });
    (received, address)
}

/// The grant of a client that authenticates with a secret.
fn grant() -> TokenForm {
    TokenForm::client_secret(
        &"legacy-batch".parse::<ClientId>().expect("a client id"),
        ClientSecret::try_from("s3cr3t".to_owned())
            .expect("a secret")
            .expose(),
    )
}

fn token() -> AccessToken {
    AccessToken::issued(TOKEN.to_owned())
}

async fn connected(address: SocketAddr) -> GatewayRpcs {
    let endpoint: Endpoint = format!("http://{address}")
        .parse()
        .expect("the test's own endpoint");
    Connection::to(&endpoint, None)
        .await
        .expect("a lazy connection needs no node yet")
        .rpcs(&Time::runtime())
}

/// An address that refuses every connection for as long as the returned socket lives: it is bound, so no
/// other process can take its port, and it never listens.
fn refusing() -> (tokio::net::TcpSocket, SocketAddr) {
    let socket = tokio::net::TcpSocket::new_v4().expect("the test's own socket");
    socket
        .bind("127.0.0.1:0".parse().expect("an address"))
        .expect("the test's own port");
    let address = socket.local_addr().expect("the test's own address");
    (socket, address)
}

/// A file of this test's own, in a directory a test may write to.
fn written(name: &str, contents: &[u8]) -> PathBuf {
    let path = std::env::temp_dir().join(format!("{}-{name}", uuid::Uuid::now_v7()));
    std::fs::write(&path, contents).expect("the test's own file");
    path
}

/// A certificate authority a gateway's certificate could have been signed by.
fn self_signed() -> String {
    rcgen::generate_simple_self_signed(vec!["ostrel.ostrel.svc".to_owned()])
        .expect("the test's own authority")
        .cert
        .pem()
}

/// A token endpoint of this test's own, which issues the token a grant asks for.
async fn issuing_tokens() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the test's own port");
    let address = listener.local_addr().expect("the test's own address");
    let endpoint = axum::Router::new().route(
        "/oauth2/token",
        axum::routing::post(|body: String| async move {
            assert_eq!(
                body, "grant_type=client_credentials&client_id=legacy-batch&client_secret=s3cr3t",
                "the grant reaches the endpoint as a form"
            );
            r#"{"access_token": "at-1", "token_type": "Bearer", "expires_in": 900}"#
        }),
    );
    tokio::spawn(async move {
        let _served = axum::serve(listener, endpoint).await;
    });
    address
}

fn one(received: &Arc<Mutex<VecDeque<Received>>>) -> Received {
    received
        .lock()
        .expect("the test's own requests")
        .pop_front()
        .expect("the node received a request")
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invoke_carries_its_header_the_caller_s_token_and_the_sdk_it_comes_from() {
    let (node, _detaches) = FakeNode::new();
    let (received, address) = served(node).await;
    let rpcs = connected(address).await;

    let mut conversation = (rpcs.invoke)(
        Call::of(OP.parse().expect("an op id"), b"the request".to_vec()).header(),
        token(),
        Following::Result,
        Link::Shared,
    )
    .await
    .expect("the node answers");

    let asked = one(&received);
    assert_eq!(asked.method, "Invoke");
    assert_eq!(asked.op, OP);
    assert_eq!(asked.payload, b"the request".to_vec());
    assert_eq!(asked.authorization, format!("Bearer {TOKEN}"));
    assert_eq!(asked.sdk, format!("ostrel-rust/{SDK_VERSION}"));
    assert_eq!(asked.capabilities, "attach,cancel_by_key,moved,progress");
    let Ok(Read::Accepted(accepted)) = conversation.read().await else {
        panic!("the node accepted the call");
    };
    assert_eq!(accepted.call_id().to_string(), CALL);
    assert_eq!(
        conversation.read().await,
        Ok(Read::Completed(Completion::Response(
            b"the response".to_vec()
        )))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invoke_and_an_attach_of_a_reader_of_branches_list_the_broadcast_capability() {
    let (node, _detaches) = FakeNode::new();
    let (received, address) = served(node).await;
    let rpcs = connected(address).await;

    let _invoked = (rpcs.invoke)(
        Call::of(OP.parse().expect("an op id"), b"the request".to_vec()).header(),
        token(),
        Following::Branches,
        Link::Shared,
    )
    .await
    .expect("the node answers");
    let invoked = one(&received);
    let _attached = (rpcs.attach)(
        AttachHeader {
            call_id: CALL.to_owned(),
            ..AttachHeader::default()
        },
        token(),
        Following::Branches,
    )
    .await
    .expect("the node answers");
    let attached = one(&received);

    assert_eq!(
        (invoked.method.as_str(), invoked.capabilities.as_str()),
        ("Invoke", "attach,broadcast,cancel_by_key,moved,progress")
    );
    assert_eq!(
        (attached.method.as_str(), attached.capabilities.as_str()),
        ("Attach", "attach,broadcast,cancel_by_key,moved,progress")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_carries_the_responder_s_hello_the_token_and_the_capabilities_of_a_responder() {
    let (node, _detaches) = FakeNode::new();
    let (received, address) = served(node).await;
    let rpcs = connected(address).await;

    let hello = crate::responder::frames::hello(None);
    let mut session = (rpcs.session)(hello, token())
        .await
        .expect("the node accepts the session");
    let welcome = std::future::poll_fn(|context| session.incoming.as_mut().poll_next(context))
        .await
        .expect("the node answers")
        .expect("with a frame");

    assert_eq!(
        welcome.frame,
        Some(session_server_frame::Frame::Welcome(Welcome {
            session_id: "session-1".to_owned(),
            ..Welcome::default()
        }))
    );
    assert_eq!(
        one(&received),
        Received {
            method: "Session".to_owned(),
            authorization: "Bearer at-1".to_owned(),
            sdk: format!("{SDK_NAME}/{SDK_VERSION}"),
            capabilities: "drain_ack,progress,resume,streams".to_owned(),
            hello_sdk: SDK_NAME.to_owned(),
            hello_protocol: "ostrel.gateway.v1".to_owned(),
            ..Received::default()
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_the_node_ended_with_a_status_is_told_by_the_node_once_the_write_half_closed() {
    let status = Status::failed_precondition("the node ended this session");
    let (node, release) = FakeNode::ending_a_session_with(status);
    let (_received, address) = served(node).await;
    let rpcs = connected(address).await;
    let mut session = (rpcs.session)(crate::responder::frames::hello(None), token())
        .await
        .expect("the node accepts the session");

    let welcome = crate::test_support::within_real_time(
        "the Welcome",
        std::future::poll_fn(|context| session.incoming.as_mut().poll_next(context)),
    )
    .await
    .expect("the node answers")
    .expect("with a frame");
    assert_eq!(
        welcome.frame,
        Some(session_server_frame::Frame::Welcome(Welcome {
            session_id: "session-1".to_owned(),
            ..Welcome::default()
        }))
    );
    assert_eq!(
        crate::responder::session::told_by_the_node(&mut session.incoming),
        crate::responder::session::Broken::Closed,
        "a node that has not ended the session has told nothing"
    );
    assert!(!session.outgoing.is_closed());

    release.send(()).expect("the node still holds the gate");
    crate::test_support::within_real_time(
        "the write half of the session to close",
        session.outgoing.closed(),
    )
    .await;

    assert_eq!(
        crate::responder::session::told_by_the_node(&mut session.incoming),
        crate::responder::session::Broken::Rpc {
            code: RpcCode::FailedPrecondition,
            message: "the node ended this session".to_owned()
        }
    );
}

/// Forwards every connection it accepts to `upstream` and counts them.
async fn counting_proxy(upstream: SocketAddr) -> (Arc<AtomicUsize>, SocketAddr) {
    let accepted = Arc::new(AtomicUsize::new(0));
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the test's own port");
    let address = listener.local_addr().expect("the test's own address");
    let counted = Arc::clone(&accepted);
    tokio::spawn(async move {
        while let Ok((mut downstream, _peer)) = listener.accept().await {
            counted.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                if let Ok(mut towards) = tokio::net::TcpStream::connect(upstream).await {
                    drop(copy_bidirectional(&mut downstream, &mut towards).await);
                }
            });
        }
    });
    (accepted, address)
}

fn attach_header() -> AttachHeader {
    AttachHeader {
        call_id: CALL.to_owned(),
        ..AttachHeader::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn every_rpc_shares_one_connection_until_the_sdk_gives_it_up_and_the_next_rpc_makes_a_new_one()
 {
    let (node, _detaches) = FakeNode::new();
    let (_received, upstream) = served(node).await;
    let (connections, address) = counting_proxy(upstream).await;
    let rpcs = connected(address).await;
    let _first = attached(&rpcs).await;
    let _second = attached(&rpcs).await;
    assert_eq!(
        connections.load(Ordering::SeqCst),
        1,
        "two attaches on one connection"
    );

    (rpcs.abandon)(None);
    let _third = attached(&rpcs).await;

    assert_eq!(connections.load(Ordering::SeqCst), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_open_when_the_sdk_gives_the_connection_up_goes_on_over_the_connection_it_had() {
    let (node, mut detaches) = FakeNode::new();
    let (_received, upstream) = served(node).await;
    let (connections, address) = counting_proxy(upstream).await;
    let rpcs = connected(address).await;
    let open = (rpcs.invoke)(
        Call::of(OP.parse().expect("an op id"), b"the request".to_vec()).header(),
        token(),
        Following::Result,
        Link::Shared,
    )
    .await
    .expect("the node answers");

    (rpcs.abandon)(None);
    open.detach().await;

    let told = tokio::time::timeout(NODE_PATIENCE, detaches.recv()).await;
    assert_eq!(
        told,
        Ok(Some(())),
        "the node was told over the old connection"
    );
    assert_eq!(
        connections.load(Ordering::SeqCst),
        1,
        "no rpc started after the abandon"
    );
}

/// An attach the node answered, read as far as the node's acceptance of it.
async fn attached(rpcs: &GatewayRpcs) -> Conversation {
    let mut conversation = crate::test_support::within_real_time(
        "the attach",
        (rpcs.attach)(attach_header(), token(), Following::Result),
    )
    .await
    .expect("the node answers");
    let read = crate::test_support::within_real_time("the acceptance", conversation.read()).await;
    let Ok(Read::Accepted(_attached)) = read else {
        panic!("the node attached the caller");
    };
    conversation
}

#[tokio::test(flavor = "multi_thread")]
async fn the_connection_to_a_node_gives_up_connecting_after_the_bound_of_a_connection_attempt() {
    let endpoint: Endpoint = "http://127.0.0.1:1".parse().expect("an endpoint");
    let connection = Connection::to(&endpoint, None)
        .await
        .expect("a lazy connection");

    assert_eq!(connection.connect_bound(), CONNECT_TIMEOUT);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attach_names_the_call_it_joins() {
    let (node, _detaches) = FakeNode::new();
    let (received, address) = served(node).await;
    let rpcs = connected(address).await;

    let mut conversation = (rpcs.attach)(
        AttachHeader {
            call_id: CALL.to_owned(),
            ..AttachHeader::default()
        },
        token(),
        Following::Result,
    )
    .await
    .expect("the node answers");

    let asked = one(&received);
    assert_eq!(asked.method, "Attach");
    assert_eq!(asked.call_id, CALL);
    assert_eq!(asked.authorization, format!("Bearer {TOKEN}"));
    let Ok(Read::Accepted(_attached)) = conversation.read().await else {
        panic!("the node attached the caller");
    };
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_names_the_call_and_the_reason_and_answers_where_it_stands() {
    let (node, _detaches) = FakeNode::new();
    let (received, address) = served(node).await;
    let rpcs = connected(address).await;

    let status = (rpcs.cancel)(
        CancelRequest {
            selector: Some(cancel_request::Selector::CallId(CALL.to_owned())),
            reason: "the user aborted".to_owned(),
            on_behalf_of: String::new(),
        },
        token(),
    )
    .await
    .expect("the node answers");

    let asked = one(&received);
    assert_eq!(asked.method, "Cancel");
    assert_eq!(asked.call_id, CALL);
    assert_eq!(asked.reason, "the user aborted");
    assert!(status.cancel_requested);
}

/// A status read of a node whose answer carries `size` bytes, over a connection bounded by `bounds`.
async fn status_of_a_response_of(size: usize, bounds: Bounds) -> Result<CallStatus, Status> {
    let (mut node, _detaches) = FakeNode::new();
    node.status_payload = Some(size);
    let (_received, address) = served(node).await;
    let endpoint: Endpoint = format!("http://{address}")
        .parse()
        .expect("the test's own endpoint");
    let rpcs = Connection::to_within(&endpoint, None, &bounds, Runner::tokio())
        .await
        .expect("a lazy connection needs no node yet")
        .rpcs(&Time::runtime());

    (rpcs.call_status)(
        GetCallRequest {
            call_id: CALL.to_owned(),
            include_result: true,
            on_behalf_of: String::new(),
        },
        token(),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_response_of_five_mebibytes_is_decoded_under_the_default_limit() {
    let status = status_of_a_response_of(5 * 1024 * 1024, Bounds::default())
        .await
        .expect("a message the node may send and tonic's own limit would refuse");

    assert_eq!(status.payload.len(), 5 * 1024 * 1024);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_decoding_limit_is_the_client_setting_and_a_message_over_it_is_refused() {
    let limit = 1024 * 1024;

    let within = status_of_a_response_of(
        limit - 1024,
        Bounds::default().max_decoding_message_bytes(limit),
    )
    .await;
    let over = status_of_a_response_of(
        limit + 1024,
        Bounds::default().max_decoding_message_bytes(limit),
    )
    .await;

    assert!(within.is_ok(), "{within:?}");
    assert_eq!(
        over.expect_err("a message over the setting").code(),
        tonic::Code::OutOfRange
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_status_read_names_the_call_and_whether_it_wants_the_result() {
    let (node, _detaches) = FakeNode::new();
    let (received, address) = served(node).await;
    let rpcs = connected(address).await;

    let status = (rpcs.call_status)(
        GetCallRequest {
            call_id: CALL.to_owned(),
            include_result: true,
            on_behalf_of: String::new(),
        },
        token(),
    )
    .await
    .expect("the node answers");

    let asked = one(&received);
    assert_eq!(asked.method, "GetCall");
    assert_eq!(asked.call_id, CALL);
    assert!(asked.include_result);
    assert_eq!(status.payload, b"the response".to_vec());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_rpc_of_a_caller_whose_node_is_gone_is_unavailable() {
    let (_held, address) = refusing();
    let rpcs = connected(address).await;

    let refused = (rpcs.call_status)(
        GetCallRequest {
            call_id: CALL.to_owned(),
            include_result: false,
            on_behalf_of: String::new(),
        },
        token(),
    )
    .await
    .expect_err("nothing serves that port");

    assert_eq!(refused.code(), tonic::Code::Unavailable);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invoke_that_could_not_connect_proves_the_request_was_never_written_on_either_link() {
    let (_held, address) = refusing();
    let rpcs = connected(address).await;

    for link in [Link::Shared, Link::Fresh] {
        let refused = (rpcs.invoke)(
            Call::of(OP.parse().expect("an op id"), b"the request".to_vec()).header(),
            token(),
            Following::Result,
            link,
        )
        .await
        .map(drop)
        .expect_err("nothing serves that port");

        assert_eq!(refused.code(), tonic::Code::Unavailable, "{link:?}");
        assert!(
            proves_never_written(&refused),
            "{link:?}: a refused connection is one no byte of the request reached: {refused:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_invoke_of_a_streaming_call_lists_only_streams_and_carries_the_frames_the_caller_writes_after_its_header()
 {
    let (mut node, _detaches) = FakeNode::new();
    let (written, mut after_the_header) = unbounded_channel();
    node.written_after_the_header = Some(written);
    let (received, address) = served(node).await;
    let rpcs = connected(address).await;

    let link = (rpcs.stream)(
        Call::opening(OP.parse().expect("an op id"))
            .first_item(b"first".to_vec())
            .header(),
        token(),
    )
    .await
    .expect("the node answers");
    link.up
        .send(InvokeClientFrame {
            frame: Some(invoke_client_frame::Frame::Item(Item {
                seq: 2,
                payload: b"second".to_vec(),
            })),
        })
        .expect("the stream is open");

    let asked = one(&received);
    assert_eq!(asked.method, "Invoke");
    assert_eq!(asked.capabilities, "streams");
    assert_eq!(asked.authorization, format!("Bearer {TOKEN}"));
    assert_eq!(asked.sdk, format!("ostrel-rust/{SDK_VERSION}"));
    assert_eq!(asked.payload, b"first".to_vec());
    let next = tokio::time::timeout(NODE_PATIENCE, after_the_header.recv()).await;
    assert_eq!(
        next,
        Ok(Some(invoke_client_frame::Frame::Item(Item {
            seq: 2,
            payload: b"second".to_vec()
        })))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn detaching_carries_a_detach_frame_to_the_node_and_closes_the_stream() {
    let (node, mut detaches) = FakeNode::new();
    let (_received, address) = served(node).await;
    let rpcs = connected(address).await;
    let conversation = (rpcs.invoke)(
        Call::of(OP.parse().expect("an op id"), b"the request".to_vec()).header(),
        token(),
        Following::Result,
        Link::Shared,
    )
    .await
    .expect("the node answers");

    conversation.detach().await;

    let told = tokio::time::timeout(NODE_PATIENCE, detaches.recv()).await;
    assert_eq!(told, Ok(Some(())), "the node was told");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_a_node_answers_without_a_status_is_refused() {
    let (node, _detaches) = FakeNode::cancelling(Cancels::WithoutStatus);
    let (_received, address) = served(node).await;
    let rpcs = connected(address).await;

    let refused = (rpcs.cancel)(
        CancelRequest {
            selector: Some(cancel_request::Selector::CallId(CALL.to_owned())),
            reason: String::new(),
            on_behalf_of: String::new(),
        },
        token(),
    )
    .await
    .expect_err("a cancel answers where the call stands");

    assert_eq!(refused.code(), tonic::Code::Internal);
    assert_eq!(refused.message(), "a cancel answered no call status");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_whose_gateway_and_token_endpoint_both_answer_is_built() {
    let (node, _detaches) = FakeNode::new();
    let (_received, gateway) = served(node).await;
    let tokens = issuing_tokens().await;
    let config = Config {
        endpoint: format!("http://{gateway}")
            .parse()
            .expect("the test's own endpoint"),
        token_endpoint: format!("http://{tokens}/oauth2/token")
            .parse()
            .expect("the test's own endpoint"),
        credentials: Credentials::ClientSecret {
            client_id: "legacy-batch".parse().expect("a client id"),
            secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
        },
        certificate_authority: None,
        bounds: Bounds::default(),
    };

    let client = Client::connect(&config)
        .await
        .expect("both endpoints answer");

    assert_eq!(format!("{client:?}"), "Client");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_is_not_built_with_a_bound_that_cannot_hold() {
    let (node, _detaches) = FakeNode::new();
    let (_received, gateway) = served(node).await;
    let tokens = issuing_tokens().await;
    let minute = Duration::from_mins(1);
    let illegal = [
        (
            "a connect bound of nothing",
            Bounds::default().connect(Duration::ZERO),
        ),
        (
            "an attempt bound of nothing",
            Bounds::default().attempt(Duration::ZERO),
        ),
        (
            "a first Session opening that waits for nothing",
            Bounds::default().session_open(Duration::ZERO, minute),
        ),
        (
            "a first Session opening that waits longer than the cap",
            Bounds::default().session_open(minute, Duration::from_secs(1)),
        ),
        (
            "a decoding limit of nothing",
            Bounds::default().max_decoding_message_bytes(0),
        ),
    ];
    for (what, bounds) in illegal {
        let config = Config {
            endpoint: format!("http://{gateway}")
                .parse()
                .expect("the test's own endpoint"),
            token_endpoint: format!("http://{tokens}/oauth2/token")
                .parse()
                .expect("the test's own endpoint"),
            credentials: Credentials::ClientSecret {
                client_id: "legacy-batch".parse().expect("a client id"),
                secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
            },
            certificate_authority: None,
            bounds,
        };

        let built = Client::connect(&config).await;

        assert!(built.is_err(), "{what} is refused when the client is built");
    }
}

#[tokio::test]
async fn an_endpoint_tonic_cannot_connect_to_is_reported() {
    let endpoint: Endpoint = "http://ostrel.ostrel.svc:7700"
        .parse()
        .expect("the test's own endpoint");

    assert!(
        Connection::to(&endpoint, None).await.is_ok(),
        "a plaintext endpoint connects lazily"
    );
}

#[tokio::test]
async fn a_tls_endpoint_verifies_against_the_system_roots_when_no_authority_is_named() {
    let endpoint: Endpoint = "https://ostrel.ostrel.svc:7700"
        .parse()
        .expect("the test's own endpoint");

    assert!(Connection::to(&endpoint, None).await.is_ok());
}

#[tokio::test]
async fn a_tls_endpoint_verifies_against_the_authority_it_was_given() {
    let endpoint: Endpoint = "https://ostrel.ostrel.svc:7700"
        .parse()
        .expect("the test's own endpoint");
    let authority = written("ostrel-sdk-authority.pem", self_signed().as_bytes());

    assert!(Connection::to(&endpoint, Some(&authority)).await.is_ok());
}

#[tokio::test]
async fn an_authority_that_cannot_be_read_is_reported() {
    let endpoint: Endpoint = "https://ostrel.ostrel.svc:7700"
        .parse()
        .expect("the test's own endpoint");

    let refused = Connection::to(&endpoint, Some(Path::new("/no/such/authority.pem")))
        .await
        .expect_err("the file does not exist");

    assert_eq!(
        refused.to_string(),
        "cannot read the certificate authority in `/no/such/authority.pem`: entity not found"
    );
}

#[tokio::test]
async fn an_authority_file_that_is_empty_is_reported() {
    let endpoint: Endpoint = "https://ostrel.ostrel.svc:7700"
        .parse()
        .expect("the test's own endpoint");
    let authority = written("ostrel-sdk-empty-authority.pem", b"");

    let refused = Connection::to(&endpoint, Some(&authority))
        .await
        .expect_err("an empty file verifies nothing");

    assert_eq!(
        refused.to_string(),
        format!(
            "the certificate authority in `{}` cannot verify a gateway",
            authority.display()
        )
    );
}

#[tokio::test]
async fn a_token_a_header_cannot_carry_refuses_the_rpc_rather_than_sending_it() {
    let refused = identified(
        GetCallRequest::default(),
        &AccessToken::issued("at\n1".to_owned()),
        CAPABILITIES,
    )
    .expect_err("a newline is no metadata value");

    assert_eq!(refused.code(), tonic::Code::InvalidArgument);
    assert_eq!(refused.message(), "the access token is no metadata value");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_posts_its_grant_as_a_form_and_reads_what_the_endpoint_answered() {
    let address = issuing_tokens().await;
    let endpoint: Endpoint = format!("http://{address}/oauth2/token")
        .parse()
        .expect("the test's own endpoint");
    let source = token_source(&endpoint);

    let answered = (source.ask)(grant()).await.expect("the endpoint answers");

    assert_eq!(answered.status, 200);
    assert_eq!(
        String::from_utf8(answered.body).expect("the endpoint answers text"),
        r#"{"access_token": "at-1", "token_type": "Bearer", "expires_in": 900}"#
    );
}

#[tokio::test]
async fn a_token_endpoint_that_cannot_be_reached_is_reported() {
    let (_held, address) = refusing();
    let endpoint: Endpoint = format!("http://{address}/oauth2/token")
        .parse()
        .expect("the test's own endpoint");
    let source = token_source(&endpoint);

    let refused = (source.ask)(grant())
        .await
        .expect_err("nothing listens on that port");

    let TokenError::EndpointUnreachable { detail } = &refused else {
        panic!("expected the endpoint to be unreachable, got {refused:?}");
    };
    assert_eq!(
        detail,
        &format!("error sending request for url (http://{address}/oauth2/token)")
    );
    assert!(refused.is_transient());
}

#[tokio::test(start_paused = true)]
async fn a_token_endpoint_that_never_answers_is_given_up_on_when_the_request_timeout_passes() {
    let silent = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the test's own port");
    let endpoint: Endpoint = format!(
        "http://{}/oauth2/token",
        silent.local_addr().expect("a port")
    )
    .parse()
    .expect("the test's own endpoint");
    let source = token_source(&endpoint);
    let asked = tokio::time::Instant::now();

    let answered = tokio::time::timeout(TOKEN_REQUEST_TIMEOUT * 3, (source.ask)(grant())).await;

    let Ok(Err(error)) = answered else {
        panic!("the request was not given up on: {answered:?}");
    };
    assert!(error.is_transient(), "{error}");
    assert!(
        error
            .to_string()
            .starts_with("the token endpoint cannot be reached:"),
        "{error}"
    );
    assert_eq!(asked.elapsed(), TOKEN_REQUEST_TIMEOUT);
}

#[tokio::test]
async fn a_client_reads_its_assertion_from_the_file_it_was_projected_into() {
    let projected = written("ostrel-sdk-assertion", b"the-assertion");
    let (_held, address) = refusing();
    let endpoint: Endpoint = format!("http://{address}/oauth2/token")
        .parse()
        .expect("the test's own endpoint");

    let read = (token_source(&endpoint).read_file)(projected.clone())
        .await
        .expect("the file was written");

    assert_eq!(read, b"the-assertion".to_vec());
}

/// A peer that accepts every connection and closes it at once, so a client that wrote to it sees the
/// connection break under its rpc. It counts nothing: a client may hand a submission to a connection that is
/// already closing, so the connections the peer accepted say nothing of the submissions the client made.
struct Resetting {
    address: SocketAddr,
    accepting: tokio::task::JoinHandle<()>,
}

impl Resetting {
    fn start() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("the test's own port");
        listener
            .set_nonblocking(true)
            .expect("the test's own listener");
        let address = listener.local_addr().expect("the test's own address");
        let accepting = tokio::spawn(async move {
            let listener = TcpListener::from_std(listener).expect("the test's own listener");
            loop {
                let (connection, _peer) = listener
                    .accept()
                    .await
                    .expect("the test's own listener accepts");
                drop(connection);
            }
        });
        Self { address, accepting }
    }

    /// Ends the peer, failing the test if its accept loop had failed before.
    async fn stop(self) {
        self.accepting.abort();
        let ended = self
            .accepting
            .await
            .expect_err("the accept loop never ends");
        assert!(
            ended.is_cancelled(),
            "the peer's accept loop failed: {ended}"
        );
    }
}

/// A client of the node at `address` whose token endpoint issues a token and whose backoff draws no wait.
async fn client_of(address: SocketAddr) -> Client {
    client_over(connected(address).await)
}

/// The same client over `rpcs`.
fn client_over(rpcs: GatewayRpcs) -> Client {
    let credentials = Credentials::ClientSecret {
        client_id: "legacy-batch".parse::<ClientId>().expect("a client id"),
        secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
    };
    let tokens = TokenSource {
        read_file: crate::test_support::no_assertion(),
        ask: Arc::new(|_form| {
            Box::pin(async {
                Ok(EndpointAnswer {
                    status: 200,
                    body: br#"{"access_token": "at-1", "expires_in": 900}"#.to_vec(),
                })
            })
        }),
    };
    Client::over(Arc::new(crate::gateway::Gateway::new(
        rpcs,
        ClientTokens::new(credentials, tokens, &Time::runtime()),
        crate::backoff::ReconnectBackoff::drawn_by(Arc::new(|_window| Duration::ZERO)),
        Time::runtime(),
    )))
}

fn keyed_call() -> Call {
    Call::of(OP.parse().expect("an op id"), b"the request".to_vec())
        .idempotency_key("order-17".to_owned())
        .deduplicating_on_its_key()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_keyed_call_whose_connection_the_peer_resets_at_open_is_submitted_again_every_time() {
    let peer = Resetting::start();
    let mut rpcs = connected(peer.address).await;
    let submissions = Arc::new(AtomicUsize::new(0));
    let invoke = Arc::clone(&rpcs.invoke);
    let counted = Arc::clone(&submissions);
    rpcs.invoke = Arc::new(move |header, token, following, link| {
        if link == Link::Shared {
            counted.fetch_add(1, Ordering::SeqCst);
        }
        invoke(header, token, following, link)
    });
    let client = client_over(rpcs);

    let failure = tokio::time::timeout(NODE_PATIENCE, client.start(keyed_call()))
        .await
        .expect("the call ends once its submissions are used")
        .expect_err("a peer that resets every connection accepts no call");

    // What this peer proves about execution is not knowable: it drops the connection at accept, so whether a
    // request byte reached the socket before the drop was observed decides between a sending proven never
    // written and one that may have been read. The two answers are pinned where the peer's own script decides
    // which it is: a `Treatment::Refuse` sending is refused by a `REFUSED_STREAM` reset, and a `Treatment::Cut`
    // one is cut only after the request arrived.
    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(
        submissions.load(Ordering::SeqCst),
        4,
        "the node may have admitted the call before it reset the connection, so every submission is made; \
         a submission whose connection never took the request is made once more on a fresh link, which is not another submission"
    );
    peer.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_whose_connection_the_peer_resets_is_refused_unavailable() {
    let peer = Resetting::start();
    let client = client_of(peer.address).await;

    let refused = tokio::time::timeout(
        NODE_PATIENCE,
        client.cancel(
            CALL.parse().expect("a call id"),
            crate::call::CancelReason::try_from(String::new()).expect("an empty reason"),
        ),
    )
    .await
    .expect("the rpc ends when the connection breaks")
    .expect_err("a peer that resets every connection answers nothing");

    assert!(
        matches!(
            &refused,
            crate::gateway::RpcFailed::Refused {
                code: RpcCode::Unavailable,
                ..
            }
        ),
        "a connection that broke under the rpc is no gateway answer, got {refused:?}"
    );
    peer.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_keyed_call_the_node_answers_cancelled_is_submitted_once_and_reaches_the_caller() {
    let node = FakeNode::refusing_every_invoke(tonic::Code::Cancelled);
    let (received, address) = served(node).await;
    let client = client_of(address).await;

    let failure = tokio::time::timeout(NODE_PATIENCE, client.start(keyed_call()))
        .await
        .expect("the call ends at the node's answer")
        .expect_err("the node refused the call");

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::BeforeAccepted {
            cause: StreamBroken::Rpc {
                code: RpcCode::Cancelled,
                message: "the node answered this status".to_owned()
            }
        })
    );
    assert_eq!(
        received.lock().expect("the test's own requests").len(),
        1,
        "an answer of the node is not a break to submit again after"
    );
}

/// What a scripted peer does with the request that arrives, in the order requests arrive on any connection.
enum Treatment {
    /// Resets the stream `REFUSED_STREAM` once the request's headers were read.
    Refuse,
    /// Resets the stream with `reason` once the request's headers were read.
    ResetWith(h2::Reason),
    /// Answers the rpc with a gRPC status and nothing else.
    Answer(tonic::Code, &'static str),
    /// Closes the connection once the request's headers were read.
    Cut,
    /// Sends `GOAWAY` with `reason` once the request's headers were read; its last stream id is the request's.
    GoAway(h2::Reason),
}

/// An HTTP/2 peer on a port of its own that treats each request as the test scripted, and records on which
/// connection (counted from zero, in accept order) each request arrived. A request is recorded before it is
/// treated, so a client that has its answer has had every earlier request counted.
struct ScriptedPeer {
    address: SocketAddr,
    seen: Arc<Mutex<Vec<usize>>>,
    headers: Arc<Mutex<Vec<http::HeaderMap>>>,
}

impl ScriptedPeer {
    fn serving(treatments: Vec<Treatment>) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("the test's own port");
        listener
            .set_nonblocking(true)
            .expect("the test's own listener");
        let address = listener.local_addr().expect("the test's own address");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let headers = Arc::new(Mutex::new(Vec::new()));
        let script = Arc::new(Mutex::new(VecDeque::from(treatments)));
        let recorded = Arc::clone(&seen);
        let recorded_headers = Arc::clone(&headers);
        tokio::spawn(async move {
            let listener = TcpListener::from_std(listener).expect("the test's own listener");
            let mut connections = 0_usize;
            while let Ok((stream, _client)) = listener.accept().await {
                let connection = connections;
                connections += 1;
                tokio::spawn(Self::serve(
                    connection,
                    stream,
                    Arc::clone(&script),
                    Arc::clone(&recorded),
                    Arc::clone(&recorded_headers),
                ));
            }
        });
        Self {
            address,
            seen,
            headers,
        }
    }

    async fn serve(
        connection: usize,
        stream: tokio::net::TcpStream,
        script: Arc<Mutex<VecDeque<Treatment>>>,
        seen: Arc<Mutex<Vec<usize>>>,
        headers: Arc<Mutex<Vec<http::HeaderMap>>>,
    ) {
        let Ok(mut served) = h2::server::handshake(stream).await else {
            return;
        };
        while let Some(Ok((request, mut respond))) = served.accept().await {
            headers
                .lock()
                .expect("the test's own record")
                .push(request.headers().clone());
            seen.lock().expect("the test's own record").push(connection);
            let treatment = script
                .lock()
                .expect("the test's own script")
                .pop_front()
                .unwrap_or(Treatment::Answer(tonic::Code::Aborted, "no treatment left"));
            match treatment {
                Treatment::Refuse => respond.send_reset(h2::Reason::REFUSED_STREAM),
                Treatment::ResetWith(reason) => respond.send_reset(reason),
                Treatment::Answer(code, message) => {
                    let answer = http::Response::builder()
                        .header("content-type", "application/grpc")
                        .header("grpc-status", (code as i32).to_string())
                        .header("grpc-message", message)
                        .body(())
                        .expect("a response");
                    respond
                        .send_response(answer, true)
                        .expect("the stream is open");
                }
                Treatment::Cut => return,
                Treatment::GoAway(reason) => served.abrupt_shutdown(reason),
            }
        }
    }

    /// The headers of each request, in the order they arrived.
    fn headers(&self) -> Vec<http::HeaderMap> {
        self.headers.lock().expect("the test's own record").clone()
    }

    /// The connection each request arrived on, in the order they arrived.
    fn seen(&self) -> Vec<usize> {
        self.seen.lock().expect("the test's own record").clone()
    }
}

fn answered_not_found() -> Treatment {
    Treatment::Answer(tonic::Code::NotFound, "the second attempt's answer")
}

fn not_found() -> Interruption {
    Interruption::BeforeAccepted {
        cause: StreamBroken::Rpc {
            code: RpcCode::NotFound,
            message: "the second attempt's answer".to_owned(),
        },
    }
}

fn unkeyed_call() -> Call {
    Call::of(OP.parse().expect("an op id"), b"the request".to_vec())
}

async fn started(client: &Client, call: Call) -> crate::outcome::Failure {
    tokio::time::timeout(NODE_PATIENCE, client.start(call))
        .await
        .expect("the call ends at its last answer")
        .expect_err("no peer of these tests accepts a call")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_the_peer_refused_is_submitted_again_on_a_fresh_connection_and_ends_as_that_ends()
{
    for call in [unkeyed_call(), keyed_call()] {
        let peer = ScriptedPeer::serving(vec![Treatment::Refuse, answered_not_found()]);
        let client = client_of(peer.address).await;

        let failure = started(&client, call).await;

        assert_eq!(failure.interruption(), Some(&not_found()));
        assert_eq!(
            peer.seen(),
            vec![0, 1],
            "the second request is on a connection other than the one that refused the first"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_the_peer_refuses_twice_ends_unavailable_after_exactly_two_requests() {
    let peer = ScriptedPeer::serving(vec![
        Treatment::Refuse,
        Treatment::Refuse,
        answered_not_found(),
    ]);
    let client = client_of(peer.address).await;

    let failure = started(&client, unkeyed_call()).await;

    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(failure.executed(), Executed::No);
    assert_eq!(peer.seen(), vec![0, 1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_the_peer_reset_with_another_reason_is_not_submitted_again() {
    let peer = ScriptedPeer::serving(vec![
        Treatment::ResetWith(h2::Reason::INTERNAL_ERROR),
        answered_not_found(),
    ]);
    let client = client_of(peer.address).await;

    let failure = started(&client, unkeyed_call()).await;

    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(failure.executed(), Executed::Unknown);
    assert_eq!(peer.seen(), vec![0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_the_peer_cut_after_the_request_arrived_is_not_submitted_again() {
    let peer = ScriptedPeer::serving(vec![Treatment::Cut, answered_not_found()]);
    let client = client_of(peer.address).await;

    let failure = started(&client, unkeyed_call()).await;

    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(failure.executed(), Executed::Unknown);
    assert_eq!(peer.seen(), vec![0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_goaway_refusing_streams_after_the_request_arrived_is_not_submitted_again() {
    let peer = ScriptedPeer::serving(vec![
        Treatment::GoAway(h2::Reason::REFUSED_STREAM),
        answered_not_found(),
    ]);
    let client = client_of(peer.address).await;

    let failure = started(&client, unkeyed_call()).await;

    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(failure.executed(), Executed::Unknown);
    assert_eq!(
        peer.seen(),
        vec![0],
        "a GOAWAY reaches streams the node processed, so it proves nothing about this request"
    );
}

const FRAME_HEADER_LEN: usize = 9;
const HTTP2_PREFACE_LEN: usize = 24;
const DATA_FRAME: u8 = 0;
const HEADERS_FRAME: u8 = 1;
const SETTINGS_FRAME: u8 = 4;
const GOAWAY_FRAME: u8 = 7;

/// A peer that speaks just enough HTTP/2 to read the first request of each connection to its message and answer
/// it with a `GOAWAY(REFUSED_STREAM)` that names no stream as processed, which the client reports on the stream
/// itself. It keeps the socket open until the client closes it, so that no reset of a close discards the `GOAWAY`.
struct GoAwayPeer {
    address: SocketAddr,
    requests: Arc<AtomicUsize>,
}

impl GoAwayPeer {
    fn serving() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("the test's own port");
        listener
            .set_nonblocking(true)
            .expect("the test's own listener");
        let address = listener.local_addr().expect("the test's own address");
        let requests = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&requests);
        tokio::spawn(async move {
            let listener = TcpListener::from_std(listener).expect("the test's own listener");
            while let Ok((stream, _client)) = listener.accept().await {
                tokio::spawn(Self::refuse_first_request(stream, Arc::clone(&counted)));
            }
        });
        Self { address, requests }
    }

    async fn refuse_first_request(mut stream: tokio::net::TcpStream, requests: Arc<AtomicUsize>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let mut preface = [0_u8; HTTP2_PREFACE_LEN];
        let mut settings = vec![0, 0, 0, SETTINGS_FRAME, 0, 0, 0, 0, 0];
        if stream.read_exact(&mut preface).await.is_err()
            || stream.write_all(&settings).await.is_err()
        {
            return;
        }
        let mut opened = false;
        loop {
            let mut header = [0_u8; FRAME_HEADER_LEN];
            if stream.read_exact(&mut header).await.is_err() {
                return;
            }
            let length =
                usize::from(header[0]) << 16 | usize::from(header[1]) << 8 | usize::from(header[2]);
            let mut payload = vec![0_u8; length];
            if stream.read_exact(&mut payload).await.is_err() {
                return;
            }
            if header[3] == HEADERS_FRAME {
                requests.fetch_add(1, Ordering::SeqCst);
                opened = true;
            }
            if opened && header[3] == DATA_FRAME {
                break;
            }
        }
        settings.clear();
        settings.extend([0, 0, 8, GOAWAY_FRAME, 0, 0, 0, 0, 0]);
        settings.extend(0_u32.to_be_bytes());
        settings.extend(u32::from(h2::Reason::REFUSED_STREAM).to_be_bytes());
        if stream.write_all(&settings).await.is_err() || stream.flush().await.is_err() {
            return;
        }
        let mut rest = Vec::new();
        drop(stream.read_to_end(&mut rest).await);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_goaway_that_says_the_stream_was_refused_is_not_submitted_again() {
    let peer = GoAwayPeer::serving();
    let client = client_of(peer.address).await;

    let failure = started(&client, unkeyed_call()).await;

    assert_eq!(
        failure.interruption(),
        Some(&Interruption::BeforeAccepted {
            cause: StreamBroken::Rpc {
                code: RpcCode::Unavailable,
                message: "h2 protocol error: http2 error".to_owned()
            }
        }),
        "the client was told of the GOAWAY, which a reset of the connection would have replaced with an io error"
    );
    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(failure.executed(), Executed::Unknown);
    assert_eq!(
        peer.requests.load(Ordering::SeqCst),
        1,
        "only a reset of the stream proves it was not processed, a GOAWAY proves nothing"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_keyed_call_refused_then_cut_on_its_fresh_connection_is_submitted_again_and_ends_as_that_ends()
 {
    let peer = ScriptedPeer::serving(vec![
        Treatment::Refuse,
        Treatment::Cut,
        answered_not_found(),
    ]);
    let client = client_of(peer.address).await;

    let failure = started(&client, keyed_call()).await;

    assert_eq!(failure.interruption(), Some(&not_found()));
    assert_eq!(
        peer.seen(),
        vec![0, 1, 2],
        "the refused request, its second sending cut on a connection of its own, and the next submission on another new one: a resubmission never takes the connection of the break"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_keyed_call_every_sending_of_which_the_peer_refuses_is_written_eight_times_and_no_more() {
    let peer = ScriptedPeer::serving(
        (0..9)
            .map(|_sending| Treatment::Refuse)
            .chain([answered_not_found()])
            .collect(),
    );
    let client = client_of(peer.address).await;

    let failure = started(&client, keyed_call()).await;

    assert_eq!(failure.code(), OutcomeCode::Unavailable);
    assert_eq!(failure.executed(), Executed::No);
    assert_eq!(
        peer.seen().len(),
        8,
        "four submissions, each written once more when proved never written"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_second_sending_on_a_fresh_connection_carries_the_headers_of_the_first() {
    let peer = ScriptedPeer::serving(vec![Treatment::Refuse, answered_not_found()]);
    let client = client_of(peer.address).await;

    let failure = started(&client, unkeyed_call()).await;

    assert_eq!(failure.interruption(), Some(&not_found()));
    assert_eq!(peer.seen(), vec![0, 1]);
    let identity = |headers: &http::HeaderMap| {
        ["authorization", SDK, CAPABILITIES_OF_SDK].map(|name| {
            headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        })
    };
    let sent = peer.headers();
    assert_eq!(
        identity(&sent[0]),
        [
            Some("Bearer at-1".to_owned()),
            Some(format!("{SDK_NAME}/{SDK_VERSION}")),
            Some(capabilities_of(Following::Result).to_owned()),
        ]
    );
    assert_eq!(identity(&sent[1]), identity(&sent[0]));
}

mod on_a_time_source {
    use std::pin::pin;
    use std::task::Poll;

    use super::*;
    use crate::manual_time::{ManualTime, poll_now};
    use crate::time::{Moment, waits};

    #[tokio::test]
    async fn a_token_endpoint_that_never_answers_is_given_up_on_when_the_source_reaches_the_request_bound()
     {
        let silent = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("the test's own port");
        let endpoint: Endpoint = format!(
            "http://{}/oauth2/token",
            silent.local_addr().expect("a port")
        )
        .parse()
        .expect("the test's own endpoint");
        let manual = ManualTime::new();
        let source = token_source_on(&endpoint, manual.time());
        let mut asking = pin!((source.ask)(grant()));
        manual
            .driven_until_asleep(&mut asking, waits::TOKEN_REQUEST, 1)
            .await;
        assert_eq!(
            manual.due(waits::TOKEN_REQUEST),
            vec![Moment::START + TOKEN_REQUEST_TIMEOUT]
        );

        manual.advance(TOKEN_REQUEST_TIMEOUT.saturating_sub(Duration::from_nanos(1)));
        assert!(poll_now(&mut asking).is_pending());
        manual.advance(Duration::from_nanos(1));

        let Poll::Ready(Err(error)) = poll_now(&mut asking) else {
            panic!("the request was not given up on");
        };
        assert!(error.is_transient(), "{error}");
        assert_eq!(
            error.to_string(),
            "the token endpoint cannot be reached: the request was not answered in time"
        );
        drop(silent);
    }
}

/// A certificate for the loopback address a gateway of a test is reached at, and its key.
struct Identity {
    cert_pem: String,
    key_pem: String,
}

fn identity_of_loopback() -> Identity {
    identity_named("127.0.0.1")
}

fn identity_named(name: &str) -> Identity {
    let issued = rcgen::generate_simple_self_signed(vec![name.to_owned()])
        .expect("a certificate for the test's own gateway");
    Identity {
        cert_pem: issued.cert.pem(),
        key_pem: issued.signing_key.serialize_pem(),
    }
}

/// A node that serves the Gateway service over TLS with `identity`.
async fn served_over_tls(node: FakeNode, identity: &Identity) -> SocketAddr {
    served_over_tls_offering(node, identity, vec![b"h2".to_vec()]).await
}

/// [`served_over_tls`], offering `alpn` as the protocols it speaks.
async fn served_over_tls_offering(
    node: FakeNode,
    identity: &Identity,
    alpn: Vec<Vec<u8>>,
) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the test's own port");
    let address = listener.local_addr().expect("the test's own address");
    let acceptor = tls_acceptor(identity, alpn);
    let (decrypted, incoming) = unbounded_channel();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _peer)) = listener.accept().await else {
                return;
            };
            let (acceptor, decrypted) = (acceptor.clone(), decrypted.clone());
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let (served, mut ours) = duplex(64 * 1024);
                if decrypted.send(Ok::<_, io::Error>(served)).is_err() {
                    return;
                }
                drop(copy_bidirectional(&mut tls, &mut ours).await);
            });
        }
    });
    tokio::spawn(async move {
        let _served = Server::builder()
            .add_service(GatewayServer::new(node))
            .serve_with_incoming(Decrypted(incoming))
            .await;
    });
    address
}

/// The gateway of a test terminates TLS with the `ring` provider named explicitly and hands the server the
/// decrypted bytes, since the server's own TLS builds its configuration from the process default provider.
fn tls_acceptor(identity: &Identity, alpn: Vec<Vec<u8>>) -> TlsAcceptor {
    let chain: Vec<CertificateDer<'static>> =
        CertificateDer::pem_slice_iter(identity.cert_pem.as_bytes())
            .collect::<Result<_, _>>()
            .expect("the test's own certificate");
    let key =
        PrivateKeyDer::from_pem_slice(identity.key_pem.as_bytes()).expect("the test's own key");
    let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("protocol versions")
    .with_no_client_auth()
    .with_single_cert(chain, key)
    .expect("the test's own material");
    config.alpn_protocols = alpn;
    TlsAcceptor::from(Arc::new(config))
}

struct Decrypted(UnboundedReceiver<Result<DuplexStream, io::Error>>);

impl Stream for Decrypted {
    type Item = Result<DuplexStream, io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_recv(context)
    }
}

async fn status_read(rpcs: &GatewayRpcs) -> Result<CallStatus, Status> {
    (rpcs.call_status)(
        GetCallRequest {
            call_id: CALL.to_owned(),
            include_result: false,
            on_behalf_of: String::new(),
        },
        token(),
    )
    .await
}

/// A connection over TLS to a gateway, whose authority file the test writes and whose time it moves.
async fn tls_connection(
    address: SocketAddr,
    authority: &Path,
) -> (GatewayRpcs, crate::manual_time::ManualTime) {
    let endpoint: Endpoint = format!("https://{address}")
        .parse()
        .expect("the test's own endpoint");
    let manual = crate::manual_time::ManualTime::new();
    let rpcs = Connection::to(&endpoint, Some(authority))
        .await
        .expect("a lazy connection needs no node yet")
        .rpcs(&manual.time());
    manual.until_asleep(waits::AUTHORITY_RELOAD, 1).await;
    (rpcs, manual)
}

async fn polled(manual: &crate::manual_time::ManualTime) {
    manual.advance(AUTHORITY_RELOAD_INTERVAL);
    manual
        .until_due(
            waits::AUTHORITY_RELOAD,
            &[manual.moment() + AUTHORITY_RELOAD_INTERVAL],
        )
        .await;
}

#[tokio::test]
async fn a_gateway_the_authority_of_the_start_does_not_sign_is_trusted_once_the_file_names_its_authority_and_the_poll_has_come()
 {
    let gateway = identity_of_loopback();
    let (node, _detaches) = FakeNode::new();
    let address = served_over_tls(node, &gateway).await;
    let authority = written("authority.pem", self_signed().as_bytes());
    let (rpcs, manual) = tls_connection(address, &authority).await;
    let before = status_read(&rpcs).await;

    std::fs::write(&authority, &gateway.cert_pem).expect("the authority is rotated");
    let not_yet = status_read(&rpcs).await;
    polled(&manual).await;
    let after = status_read(&rpcs).await;

    assert_eq!(
        before.err().map(|status| status.code()),
        Some(tonic::Code::Unavailable)
    );
    assert_eq!(
        not_yet.err().map(|status| status.code()),
        Some(tonic::Code::Unavailable),
        "until the poll the channel trusts the authority it started with"
    );
    assert_eq!(
        after.expect("the gateway is trusted now").payload,
        b"the response".to_vec()
    );
}

#[tokio::test]
async fn an_authority_file_that_cannot_be_used_keeps_the_authority_in_use_and_says_so_once() {
    let gateway = identity_of_loopback();
    let (node, _detaches) = FakeNode::new();
    let address = served_over_tls(node, &gateway).await;
    let authority = written("authority.pem", gateway.cert_pem.as_bytes());
    let (rpcs, manual) = tls_connection(address, &authority).await;
    assert!(status_read(&rpcs).await.is_ok());
    let (logs, _guard) = crate::responder::test_support::captured();

    std::fs::write(&authority, "this is no certificate").expect("the authority is damaged");
    polled(&manual).await;
    polled(&manual).await;

    assert!(
        status_read(&rpcs).await.is_ok(),
        "the authority the channel started with still verifies the gateway"
    );
    let text = logs.text();
    assert_eq!(
        text.matches("could not be reloaded").count(),
        1,
        "the same bad file is said once: {text}"
    );
    assert!(text.contains("WARN"), "{text}");
}

#[tokio::test]
async fn an_authority_file_that_vanished_keeps_the_authority_in_use() {
    let gateway = identity_of_loopback();
    let (node, _detaches) = FakeNode::new();
    let address = served_over_tls(node, &gateway).await;
    let authority = written("authority.pem", gateway.cert_pem.as_bytes());
    let (rpcs, manual) = tls_connection(address, &authority).await;
    let (logs, _guard) = crate::responder::test_support::captured();

    std::fs::remove_file(&authority).expect("the authority is removed");
    polled(&manual).await;

    assert!(status_read(&rpcs).await.is_ok());
    assert!(
        logs.text().contains("could not be reloaded"),
        "{}",
        logs.text()
    );
}

#[tokio::test]
async fn an_authority_file_that_did_not_change_is_never_swapped_for_a_new_channel() {
    let gateway = identity_of_loopback();
    let (node, _detaches) = FakeNode::new();
    let address = served_over_tls(node, &gateway).await;
    let authority = written("authority.pem", gateway.cert_pem.as_bytes());
    let endpoint: Endpoint = format!("https://{address}")
        .parse()
        .expect("the test's own endpoint");
    let manual = crate::manual_time::ManualTime::new();
    let connection = Connection::to(&endpoint, Some(&authority))
        .await
        .expect("a lazy connection needs no node yet");
    let current = Arc::clone(&connection.current);
    let _rpcs = connection.rpcs(&manual.time());
    manual.until_asleep(waits::AUTHORITY_RELOAD, 1).await;
    let swaps = || current.swaps.load(Ordering::SeqCst);

    std::fs::write(&authority, gateway.cert_pem.as_bytes()).expect("the file is written again");
    polled(&manual).await;
    manual.until_asleep(waits::AUTHORITY_RELOAD, 1).await;
    polled(&manual).await;
    manual.until_asleep(waits::AUTHORITY_RELOAD, 1).await;
    let unchanged = swaps();
    std::fs::write(&authority, self_signed().as_bytes()).expect("the authority is rotated");
    polled(&manual).await;
    manual.until_asleep(waits::AUTHORITY_RELOAD, 1).await;

    assert_eq!(
        unchanged, 0,
        "a file with the contents in use swaps nothing"
    );
    assert_eq!(swaps(), 1, "a file with other contents swaps once");
}

#[tokio::test]
async fn an_authority_file_that_holds_no_certificate_is_refused_at_the_start() {
    let endpoint: Endpoint = "https://ostrel.ostrel.svc:7700"
        .parse()
        .expect("the test's own endpoint");
    let authority = written(
        "ostrel-sdk-no-certificate-authority.pem",
        b"this is no certificate",
    );

    let refused = Connection::to(&endpoint, Some(&authority))
        .await
        .expect_err("a file with no certificate verifies nothing");

    assert!(
        matches!(&refused, ConnectError::AuthorityUnusable { path } if *path == authority),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        format!(
            "the certificate authority in `{}` cannot verify a gateway",
            authority.display()
        )
    );
}

#[tokio::test]
async fn a_plaintext_connection_and_one_with_the_system_roots_poll_nothing() {
    let manual = crate::manual_time::ManualTime::new();
    let plain: Endpoint = "http://127.0.0.1:1".parse().expect("an endpoint");
    let rooted: Endpoint = "https://127.0.0.1:1".parse().expect("an endpoint");

    let _plain = Connection::to(&plain, None)
        .await
        .expect("connects lazily")
        .rpcs(&manual.time());
    let _rooted = Connection::to(&rooted, None)
        .await
        .expect("connects lazily")
        .rpcs(&manual.time());

    assert_eq!(manual.asleep(waits::AUTHORITY_RELOAD), 0);
}

// ---- the connector

use crate::channel::{Dialer, Driven, Runner, Unwritten, client_config};

/// A request no gateway method would accept, sent in the absolute form a connection carries it in: what comes back
/// says only that the connection works.
async fn probed(
    sender: &mut crate::channel::Sender,
    address: SocketAddr,
    scheme: &str,
) -> hyper::Response<hyper::body::Incoming> {
    let request = http::Request::post(format!(
        "{scheme}://{address}/ostrel.gateway.v1.Gateway/GetCall"
    ))
    .header("content-type", "application/grpc")
    .header("te", "trailers")
    .body(tonic::body::Body::empty())
    .expect("a request");
    crate::test_support::within_real_time("the answer", sender.send_request(request))
        .await
        .expect("the node answers")
}

fn dialer(endpoint: &str, authority: Option<&[u8]>) -> Dialer {
    Dialer::new(
        &endpoint.parse().expect("the test's own endpoint"),
        endpoint
            .starts_with("https")
            .then(|| client_config(authority).expect("a configuration")),
        Duration::from_secs(5),
        Runner::tokio(),
    )
    .expect("a dialer")
}

#[tokio::test]
async fn a_dialer_reaches_a_plaintext_node_over_http2() {
    let (node, _detaches) = FakeNode::new();
    let (_received, address) = served(node).await;

    let mut sender = dialer(&format!("http://{address}"), None)
        .dial()
        .await
        .expect("the node accepts");

    let answered = probed(&mut sender, address, "http").await;
    assert_eq!(answered.version(), http::Version::HTTP_2);
    assert_eq!(answered.status(), http::StatusCode::OK);
}

#[tokio::test]
async fn a_dialer_reaches_a_tls_node_its_authority_signed_over_http2() {
    let gateway = identity_of_loopback();
    let (node, _detaches) = FakeNode::new();
    let address = served_over_tls(node, &gateway).await;

    let mut sender = dialer(
        &format!("https://{address}"),
        Some(gateway.cert_pem.as_bytes()),
    )
    .dial()
    .await
    .expect("the node's certificate is trusted");

    let answered = probed(&mut sender, address, "https").await;
    assert_eq!(answered.version(), http::Version::HTTP_2);
    assert_eq!(answered.status(), http::StatusCode::OK);
}

#[tokio::test]
async fn a_dialer_does_not_connect_to_a_tls_node_its_authority_did_not_sign() {
    let (node, _detaches) = FakeNode::new();
    let received = Arc::clone(&node.received);
    let address = served_over_tls(node, &identity_of_loopback()).await;

    let refused = dialer(
        &format!("https://{address}"),
        Some(self_signed().as_bytes()),
    )
    .dial()
    .await
    .expect_err("the certificate is not the authority's");

    assert!(
        refused.to_string().contains("certificate"),
        "{refused}: {:?}",
        std::error::Error::source(&refused)
    );
    assert!(received.lock().expect("the test's own requests").is_empty());
}

#[tokio::test]
async fn a_dialer_does_not_connect_to_a_tls_node_that_does_not_negotiate_http2() {
    for (what, alpn, said) in [
        (
            "http/1.1",
            vec![b"http/1.1".to_vec()],
            "NoApplicationProtocol",
        ),
        ("no protocol", Vec::new(), "did not negotiate HTTP/2"),
    ] {
        let (node, _detaches) = FakeNode::new();
        let received = Arc::clone(&node.received);
        let gateway = identity_of_loopback();
        let address = served_over_tls_offering(node, &gateway, alpn).await;

        let refused = dialer(
            &format!("https://{address}"),
            Some(gateway.cert_pem.as_bytes()),
        )
        .dial()
        .await
        .expect_err("the node does not speak HTTP/2");

        assert!(refused.to_string().contains(said), "{what}: {refused}");
        assert!(received.lock().expect("the test's own requests").is_empty());
    }
}

#[tokio::test]
async fn a_dialer_does_not_connect_to_a_tls_node_whose_certificate_the_authority_signed_for_another_name()
 {
    let (node, _detaches) = FakeNode::new();
    let received = Arc::clone(&node.received);
    let gateway = identity_named("another.example");
    let address = served_over_tls(node, &gateway).await;

    let refused = dialer(
        &format!("https://{address}"),
        Some(gateway.cert_pem.as_bytes()),
    )
    .dial()
    .await
    .expect_err("the certificate names another host");

    assert!(
        refused.to_string().contains("TLS handshake failed")
            && format!("{:?}", std::error::Error::source(&refused)).contains("NotValidForName"),
        "{refused}: {:?}",
        std::error::Error::source(&refused)
    );
    assert!(received.lock().expect("the test's own requests").is_empty());
}

#[tokio::test]
async fn a_dialer_that_cannot_connect_says_the_request_was_never_written_and_why() {
    let (_taken, address) = refusing();

    let refused = dialer(&format!("http://{address}"), None)
        .dial()
        .await
        .expect_err("nothing listens");

    let mut link: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(&refused);
    let mut kind = None;
    while let Some(error) = link {
        kind = kind.or_else(|| error.downcast_ref::<io::Error>().map(io::Error::kind));
        link = error.source();
    }
    assert_eq!(kind, Some(io::ErrorKind::ConnectionRefused), "{refused:?}");
    let _typed: &Unwritten = &refused;
}

#[tokio::test]
async fn a_dialer_gives_up_on_a_node_that_accepts_and_never_speaks_after_the_connect_bound() {
    let silent = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the test's own port");
    let address = silent.local_addr().expect("the test's own address");
    let held = tokio::spawn(async move {
        let _peer = silent.accept().await;
        std::future::pending::<()>().await;
    });
    let dialer = Dialer::new(
        &format!("https://{address}").parse().expect("an endpoint"),
        Some(client_config(Some(self_signed().as_bytes())).expect("a configuration")),
        Duration::from_millis(50),
        Runner::tokio(),
    )
    .expect("a dialer");

    let refused = Box::pin(crate::test_support::within_real_time(
        "the dial",
        dialer.dial(),
    ))
    .await
    .expect_err("the node never answers the first packet");

    assert!(refused.to_string().contains("time"), "{refused}");
    held.abort();
}

// ---- the channel

use crate::channel::OwnedChannel;
use ostrel_gateway_proto::ostrel::gateway::v1::gateway_client::GatewayClient;

fn channel_to(endpoint: &str, authority: Option<&[u8]>) -> OwnedChannel {
    OwnedChannel::new(dialer(endpoint, authority))
}

async fn read_status(channel: OwnedChannel) -> Result<CallStatus, Status> {
    let mut client = GatewayClient::new(channel);
    let mut request = Request::new(GetCallRequest {
        call_id: CALL.to_owned(),
        include_result: false,
        on_behalf_of: String::new(),
    });
    request.metadata_mut().insert(
        "authorization",
        value("Bearer at-1").expect("a metadata value"),
    );
    crate::test_support::within_real_time("the status", client.get_call(request))
        .await
        .map(Response::into_inner)
}

#[tokio::test]
async fn a_channel_carries_an_rpc_of_the_generated_client_to_a_plaintext_node() {
    let (node, _detaches) = FakeNode::new();
    let (_received, address) = served(node).await;

    let status = read_status(channel_to(&format!("http://{address}"), None)).await;

    assert_eq!(status.expect("the node answers").call_id, CALL);
}

#[tokio::test]
async fn a_channel_carries_an_rpc_of_the_generated_client_to_a_tls_node() {
    let gateway = identity_of_loopback();
    let (node, _detaches) = FakeNode::new();
    let address = served_over_tls(node, &gateway).await;

    let status = read_status(channel_to(
        &format!("https://{address}"),
        Some(gateway.cert_pem.as_bytes()),
    ))
    .await;

    assert_eq!(status.expect("the node answers").call_id, CALL);
}

#[tokio::test]
async fn a_channel_connects_when_the_first_request_needs_it_and_every_request_shares_the_connection()
 {
    let (node, _detaches) = FakeNode::new();
    let (_received, upstream) = served(node).await;
    let (connections, address) = counting_proxy(upstream).await;
    let channel = channel_to(&format!("http://{address}"), None);
    assert_eq!(
        connections.load(Ordering::SeqCst),
        0,
        "nothing connects before a request"
    );

    for _ in 0..3 {
        read_status(channel.clone())
            .await
            .expect("the node answers");
    }

    assert_eq!(connections.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn requests_that_start_together_on_a_new_channel_make_one_connection() {
    let (node, _detaches) = FakeNode::new();
    let (_received, upstream) = served(node).await;
    let (connections, address) = counting_proxy(upstream).await;
    let channel = channel_to(&format!("http://{address}"), None);

    let asking: Vec<_> = (0..8)
        .map(|_| tokio::spawn(read_status(channel.clone())))
        .collect();
    let mut answers = Vec::new();
    for asked in asking {
        answers.push(asked.await.expect("the task ends"));
    }

    assert!(answers.iter().all(Result::is_ok), "{answers:?}");
    assert_eq!(connections.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_fresh_channel_makes_a_connection_of_its_own() {
    let (node, _detaches) = FakeNode::new();
    let (_received, upstream) = served(node).await;
    let (connections, address) = counting_proxy(upstream).await;
    let channel = channel_to(&format!("http://{address}"), None);
    read_status(channel.clone())
        .await
        .expect("the node answers");

    read_status(channel.fresh())
        .await
        .expect("the node answers");
    read_status(channel.clone())
        .await
        .expect("the node answers");

    assert_eq!(
        connections.load(Ordering::SeqCst),
        2,
        "the shared one and the fresh one"
    );
}

/// A node that accepts every connection and never says a word, and how many it accepted.
async fn never_speaking() -> (Arc<AtomicUsize>, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the test's own port");
    let address = listener.local_addr().expect("the test's own address");
    let accepted = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&accepted);
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((peer, _address)) = listener.accept().await {
            held.push(peer);
            counted.fetch_add(1, Ordering::SeqCst);
        }
    });
    (accepted, address)
}

async fn until_accepted(accepted: &Arc<AtomicUsize>, count: usize) {
    crate::test_support::within_real_time("the node accepting", async {
        while accepted.load(Ordering::SeqCst) < count {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

/// A channel to a node over TLS, which a node that never speaks leaves in the handshake: the dial is what runs out.
fn dialing_within(address: SocketAddr, connect: Duration) -> OwnedChannel {
    OwnedChannel::new(
        Dialer::new(
            &format!("https://{address}").parse().expect("an endpoint"),
            Some(client_config(Some(self_signed().as_bytes())).expect("a configuration")),
            connect,
            Runner::tokio(),
        )
        .expect("a dialer"),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_that_wait_for_a_dial_that_failed_take_its_failure_and_do_not_dial_again() {
    let (accepted, address) = never_speaking().await;
    let channel = dialing_within(address, Duration::from_secs(1));
    let first = tokio::spawn(read_status(channel.clone()));
    until_accepted(&accepted, 1).await;

    let waiting: Vec<_> = (0..3)
        .map(|_| tokio::spawn(read_status(channel.clone())))
        .collect();
    let mut answers = vec![first.await.expect("the task ends")];
    for waited in waiting {
        answers.push(waited.await.expect("the task ends"));
    }

    assert!(
        answers.iter().all(|answer| answer
            .as_ref()
            .is_err_and(|status| status.code() == tonic::Code::Unavailable)),
        "{answers:?}"
    );
    assert_eq!(
        accepted.load(Ordering::SeqCst),
        1,
        "one dial, whose failure the requests that waited for it were told"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_starts_after_a_dial_failed_dials_again() {
    let (accepted, address) = never_speaking().await;
    let channel = dialing_within(address, Duration::from_millis(200));

    let first = read_status(channel.clone()).await;
    let second = read_status(channel.clone()).await;

    assert!(first.is_err() && second.is_err());
    assert_eq!(accepted.load(Ordering::SeqCst), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_the_gateway_opened_names_the_connection_it_was_opened_on() {
    let (node, _detaches) = FakeNode::new();
    let (_received, address) = served(node).await;
    let rpcs = connected(address).await;
    let credentials = Credentials::ClientSecret {
        client_id: "legacy-batch".parse::<ClientId>().expect("a client id"),
        secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
    };
    let tokens = TokenSource {
        read_file: crate::test_support::no_assertion(),
        ask: Arc::new(|_form| {
            Box::pin(async {
                Ok(EndpointAnswer {
                    status: 200,
                    body: br#"{"access_token": "at-1", "expires_in": 900}"#.to_vec(),
                })
            })
        }),
    };
    let gateway = crate::gateway::Gateway::new(
        rpcs,
        ClientTokens::new(credentials, tokens, &Time::runtime()),
        crate::backoff::ReconnectBackoff::drawn_by(Arc::new(|_window| Duration::ZERO)),
        Time::runtime(),
    );

    let opened = gateway
        .invoke(
            ostrel_gateway_proto::ostrel::gateway::v1::CallHeader::default(),
            crate::gateway::Following::Result,
        )
        .await
        .expect("the node answers");

    assert!(
        opened.connection().is_some(),
        "the stream says which connection it runs on, which is the one to give up if it breaks"
    );
}

#[tokio::test]
async fn a_late_abandonment_of_a_connection_that_was_given_up_already_keeps_the_one_made_since() {
    use crate::channel::Probe;
    let (node, _detaches) = FakeNode::new();
    let (_received, upstream) = served(node).await;
    let (connections, address) = counting_proxy(upstream).await;
    let channel = channel_to(&format!("http://{address}"), None);
    let first = Probe::new();
    first
        .watching(read_status(channel.clone()))
        .await
        .expect("the node answers");
    let failed = first.connection();
    assert!(failed.is_some(), "the request was sent on a connection");
    channel.give_up(None);
    read_status(channel.clone())
        .await
        .expect("the node answers");

    channel.give_up(failed);
    read_status(channel.clone())
        .await
        .expect("the node answers");

    assert_eq!(
        connections.load(Ordering::SeqCst),
        2,
        "the abandonment of the first connection left the second, which did not fail"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dial_that_runs_out_its_own_bound_inside_the_bound_of_an_attempt_ends_the_request_unwritten_and_it_is_submitted_again()
 {
    let (accepted, address) = never_speaking().await;
    let manual = crate::manual_time::ManualTime::new();
    let endpoint: Endpoint = format!("https://{address}")
        .parse()
        .expect("the test's own endpoint");
    let authority = written("authority.pem", self_signed().as_bytes());
    let bounds = Bounds::default().connect(Duration::from_millis(500));
    let rpcs = Connection::to_within(
        &endpoint,
        Some(&authority),
        &bounds,
        crate::channel::Runner::tokio(),
    )
    .await
    .expect("a lazy connection needs no node yet")
    .rpcs(&manual.time());
    let credentials = Credentials::ClientSecret {
        client_id: "legacy-batch".parse::<ClientId>().expect("a client id"),
        secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
    };
    let tokens = TokenSource {
        read_file: crate::test_support::no_assertion(),
        ask: Arc::new(|_form| {
            Box::pin(async {
                Ok(EndpointAnswer {
                    status: 200,
                    body: br#"{"access_token": "at-1", "expires_in": 900}"#.to_vec(),
                })
            })
        }),
    };
    let gateway = Arc::new(crate::gateway::Gateway::new(
        rpcs,
        ClientTokens::new(credentials, tokens, &manual.time()),
        crate::backoff::ReconnectBackoff::drawn_by(Arc::new(|_window| Duration::ZERO)),
        manual.time(),
    ));
    let invoking = {
        let gateway = Arc::clone(&gateway);
        tokio::spawn(async move {
            gateway
                .invoke(
                    ostrel_gateway_proto::ostrel::gateway::v1::CallHeader::default(),
                    crate::gateway::Following::Result,
                )
                .await
                .map(drop)
        })
    };
    until_accepted(&accepted, 1).await;

    manual.advance(Bounds::DEFAULT_ATTEMPT);
    let ended = crate::test_support::within_real_time("the invoke ending", invoking)
        .await
        .expect("the task ends");

    assert!(
        matches!(&ended, Err(crate::gateway::RpcFailed::Unwritten { .. })),
        "the dial gave up on its own bound, which proves nothing was written, and no node was taken for silent: {ended:?}"
    );
    assert_eq!(
        accepted.load(Ordering::SeqCst),
        2,
        "the request was submitted again on a connection of its own"
    );
}

#[tokio::test]
async fn a_channel_that_gave_its_connection_up_makes_a_new_one_for_the_next_request() {
    let (node, _detaches) = FakeNode::new();
    let (_received, upstream) = served(node).await;
    let (connections, address) = counting_proxy(upstream).await;
    let channel = channel_to(&format!("http://{address}"), None);
    read_status(channel.clone())
        .await
        .expect("the node answers");
    assert!(channel.is_connected());

    channel.give_up(None);

    assert!(!channel.is_connected());
    read_status(channel.clone())
        .await
        .expect("the node answers");
    assert_eq!(connections.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_channel_whose_connection_the_node_closed_makes_a_new_one_for_the_next_request() {
    let (node, _detaches) = FakeNode::new();
    let (_received, upstream) = served(node).await;
    let (connections, severed, address) = severable_proxy(upstream).await;
    let channel = channel_to(&format!("http://{address}"), None);
    read_status(channel.clone())
        .await
        .expect("the node answers");

    severed.send_replace(1);
    while channel.is_connected() {
        tokio::task::yield_now().await;
    }

    read_status(channel.clone())
        .await
        .expect("the node answers");
    assert_eq!(connections.load(Ordering::SeqCst), 2);
}

/// [`counting_proxy`] whose connections the test can cut: the returned sender, once it sends a number above the
/// last, ends every connection the proxy carries.
async fn severable_proxy(
    upstream: SocketAddr,
) -> (
    Arc<AtomicUsize>,
    tokio::sync::watch::Sender<u32>,
    SocketAddr,
) {
    let accepted = Arc::new(AtomicUsize::new(0));
    let (severed, cut) = tokio::sync::watch::channel(0);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the test's own port");
    let address = listener.local_addr().expect("the test's own address");
    let counted = Arc::clone(&accepted);
    tokio::spawn(async move {
        while let Ok((mut downstream, _peer)) = listener.accept().await {
            let mut cut = cut.clone();
            let born = *cut.borrow();
            counted.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let Ok(mut towards) = tokio::net::TcpStream::connect(upstream).await else {
                    return;
                };
                tokio::select! {
                    _carried = copy_bidirectional(&mut downstream, &mut towards) => {}
                    _cut = cut.wait_for(|number| *number > born) => {}
                }
            });
        }
    });
    (accepted, severed, address)
}

// ---- a request hyper proves unwritten

/// The tasks that drive the connections a test makes, held where the test says: while it holds, a connection is
/// made and nothing reads it, so that the test decides when the connection learns of what happened to it.
struct Held {
    tasks: Mutex<Vec<Option<Driven>>>,
    arrived: tokio::sync::Notify,
    holding: std::sync::atomic::AtomicBool,
}

impl Held {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            tasks: Mutex::new(Vec::new()),
            arrived: tokio::sync::Notify::new(),
            holding: std::sync::atomic::AtomicBool::new(true),
        })
    }

    fn runner(self: &Arc<Self>) -> Runner {
        let held = Arc::clone(self);
        Runner::new(move |task| {
            if held.holding.load(Ordering::SeqCst) {
                held.tasks
                    .lock()
                    .expect("the test's own tasks")
                    .push(Some(task));
                held.arrived.notify_one();
            } else {
                drop(tokio::spawn(task));
            }
        })
    }

    /// Waits until `count` tasks are held.
    async fn until(&self, count: usize) {
        while self.tasks.lock().expect("the test's own tasks").len() < count {
            crate::test_support::within_real_time("a held task", self.arrived.notified()).await;
        }
    }

    /// Lets the held task `index` run, and answers when it ended.
    fn release(&self, index: usize) -> tokio::sync::oneshot::Receiver<()> {
        let task = self.tasks.lock().expect("the test's own tasks")[index]
            .take()
            .expect("a task is released once");
        let (ended, done) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            task.await;
            let _ended = ended.send(());
        });
        done
    }

    fn stop_holding(&self) {
        self.holding.store(false, Ordering::SeqCst);
    }
}

/// Holds the first connection a channel makes, cuts it at the node, and lets it learn so only after a request is
/// queued on it. The tasks of a connection are, in the order hyper and the dialer start them, the one that reads
/// and writes the socket and the one that takes the queued requests.
async fn closed_under_a_queued_request(
    held: &Arc<Held>,
    connections: &Arc<AtomicUsize>,
    severed: &tokio::sync::watch::Sender<u32>,
) {
    held.until(2).await;
    until_accepted(connections, 1).await;
    held.stop_holding();
    severed.send_replace(1);
    crate::test_support::within_real_time("the socket's end", held.release(0))
        .await
        .expect("the socket's task ends");
    crate::test_support::within_real_time("the queue's end", held.release(1))
        .await
        .expect("the queue's task ends");
}

#[tokio::test]
async fn a_request_queued_on_a_connection_that_closes_before_it_is_taken_comes_back_unwritten() {
    let (node, _detaches) = FakeNode::new();
    let received = Arc::clone(&node.received);
    let (_received, upstream) = served(node).await;
    let (connections, severed, address) = severable_proxy(upstream).await;
    let held = Held::new();
    let channel = OwnedChannel::new(
        Dialer::new(
            &format!("http://{address}").parse().expect("an endpoint"),
            None,
            Duration::from_secs(5),
            held.runner(),
        )
        .expect("a dialer"),
    );
    let asking = tokio::spawn(read_status(channel.clone()));

    closed_under_a_queued_request(&held, &connections, &severed).await;

    let refused = asking
        .await
        .expect("the task ends")
        .expect_err("the connection closed under the request");
    assert!(
        proves_never_written(&refused),
        "hyper handed the request back: {refused:?}"
    );
    assert_eq!(refused.code(), tonic::Code::Unavailable);
    assert!(
        refused.message().contains("before the request reached it"),
        "the request was handed back by the connection that closed under it, not refused at the readiness check: {}",
        refused.message()
    );
    assert!(received.lock().expect("the test's own requests").is_empty());
}

/// A hook that, for the first connection a channel dials, waits until the node accepted it, cuts it at the proxy
/// and answers once the sdk has seen it closed; it does nothing for the connections after. Each call of the hook
/// writes down how many requests the node had received when it was done, and `dials` counts the calls.
fn cutting_the_first_dial(
    connections: &Arc<AtomicUsize>,
    severed: tokio::sync::watch::Sender<u32>,
    received: &Arc<Mutex<VecDeque<Received>>>,
) -> (AfterDial, Arc<AtomicUsize>, Arc<Mutex<Vec<usize>>>) {
    let dials = Arc::new(AtomicUsize::new(0));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let severed = Arc::new(severed);
    let hook: AfterDial = {
        let (dials, seen) = (Arc::clone(&dials), Arc::clone(&seen));
        let (connections, received) = (Arc::clone(connections), Arc::clone(received));
        Arc::new(move |dialed: DialedConnection| {
            let first = dials.fetch_add(1, Ordering::SeqCst) == 0;
            let (connections, severed) = (Arc::clone(&connections), Arc::clone(&severed));
            let (received, seen) = (Arc::clone(&received), Arc::clone(&seen));
            Box::pin(async move {
                if first {
                    until_accepted(&connections, 1).await;
                    severed.send_replace(1);
                    crate::test_support::within_real_time("the close", dialed.until_closed()).await;
                }
                seen.lock()
                    .expect("the test's own record")
                    .push(received.lock().expect("the test's own requests").len());
            })
        })
    };
    (hook, dials, seen)
}

#[tokio::test]
async fn a_connection_cut_between_its_dial_and_the_first_write_is_the_one_the_call_was_to_use_and_it_is_served_once()
 {
    for call in [unkeyed_call(), keyed_call()] {
        let (node, _detaches) = FakeNode::new();
        let (received, upstream) = served(node).await;
        let (connections, severed, address) = severable_proxy(upstream).await;
        let (hook, dials, seen) = cutting_the_first_dial(&connections, severed, &received);
        let endpoint: Endpoint = format!("http://{address}").parse().expect("an endpoint");
        let rpcs = Connection::to_within_hooked(
            &endpoint,
            None,
            &Bounds::default(),
            Runner::tokio(),
            hook,
        )
        .await
        .expect("a lazy connection")
        .rpcs(&Time::runtime());
        let client = client_over(rpcs);

        let completion = Box::pin(crate::test_support::within_real_time(
            "the call",
            client.call(call),
        ))
        .await;

        assert_eq!(completion, Completion::Response(b"the response".to_vec()));
        let served = received.lock().expect("the test's own requests").clone();
        assert_eq!(
            served
                .iter()
                .map(|each| each.method.as_str())
                .collect::<Vec<_>>(),
            ["Invoke"],
            "the node ran the call once"
        );
        assert_eq!(connections.load(Ordering::SeqCst), 2);
        assert_eq!(
            dials.load(Ordering::SeqCst),
            2,
            "one hook call for each dial"
        );
        assert_eq!(
            *seen.lock().expect("the test's own record"),
            [0, 0],
            "the node had received nothing when either hook call ended: the hook runs before the first write"
        );
    }
}

#[tokio::test]
async fn a_request_that_starts_while_the_hook_holds_a_new_connection_waits_for_the_hook_and_does_not_write_on_it()
 {
    use crate::channel::Probe;
    let (node, _detaches) = FakeNode::new();
    let (received, address) = served(node).await;
    let (entered, mut hook_entered) = unbounded_channel::<()>();
    let (release, released) = tokio::sync::watch::channel(false);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let hook: AfterDial = {
        let (received, seen) = (Arc::clone(&received), Arc::clone(&seen));
        Arc::new(move |_dialed| {
            let (entered, mut released) = (entered.clone(), released.clone());
            let (received, seen) = (Arc::clone(&received), Arc::clone(&seen));
            Box::pin(async move {
                entered.send(()).expect("the test listens");
                let _opened = released.wait_for(|opened| *opened).await;
                seen.lock()
                    .expect("the test's own record")
                    .push(received.lock().expect("the test's own requests").len());
            })
        })
    };
    let channel =
        OwnedChannel::new(dialer(&format!("http://{address}"), None).calling_after_dial(hook));
    let first = tokio::spawn(read_status(channel.clone()));
    crate::test_support::within_real_time("the hook to be entered", hook_entered.recv())
        .await
        .expect("the hook is called");
    let probe = Probe::new();
    let mut second = tokio::spawn({
        let (probe, channel) = (Arc::clone(&probe), channel.clone());
        async move { probe.watching(read_status(channel)).await }
    });

    tokio::select! {
        () = probe.until_dialing() => {}
        served = &mut second => panic!(
            "the second request was served while the hook held the connection: {served:?}"
        ),
    }
    release.send_replace(true);

    first
        .await
        .expect("the task ends")
        .expect("the node answers the first");
    second
        .await
        .expect("the task ends")
        .expect("the node answers the second");
    assert_eq!(
        *seen.lock().expect("the test's own record"),
        [0],
        "the node had received nothing when the hook ended"
    );
    assert_eq!(received.lock().expect("the test's own requests").len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_connected_with_a_hook_calls_it_once_for_the_connection_its_first_call_dials() {
    let (node, _detaches) = FakeNode::new();
    let (_received, gateway) = served(node).await;
    let tokens = issuing_tokens().await;
    let config = Config {
        endpoint: format!("http://{gateway}")
            .parse()
            .expect("the test's own endpoint"),
        token_endpoint: format!("http://{tokens}/oauth2/token")
            .parse()
            .expect("the test's own endpoint"),
        credentials: Credentials::ClientSecret {
            client_id: "legacy-batch".parse().expect("a client id"),
            secret: ClientSecret::try_from("s3cr3t".to_owned()).expect("a secret"),
        },
        certificate_authority: None,
        bounds: Bounds::default(),
    };
    let dials = Arc::new(AtomicUsize::new(0));
    let hook: AfterDial = {
        let dials = Arc::clone(&dials);
        Arc::new(move |_dialed| {
            dials.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {})
        })
    };

    let client = Client::connect_with_hooks(&config, Time::runtime(), hook)
        .await
        .expect("both endpoints answer");

    assert_eq!(
        dials.load(Ordering::SeqCst),
        0,
        "a client dials when its first rpc needs the connection"
    );
    assert_eq!(
        client.call(unkeyed_call()).await,
        Completion::Response(b"the response".to_vec())
    );
    assert_eq!(dials.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_call_started_as_its_connection_breaks_is_submitted_again_and_served_once() {
    for call in [unkeyed_call(), keyed_call()] {
        let (node, _detaches) = FakeNode::new();
        let (received, upstream) = served(node).await;
        let (connections, severed, address) = severable_proxy(upstream).await;
        let held = Held::new();
        let endpoint: Endpoint = format!("http://{address}").parse().expect("an endpoint");
        let rpcs = Connection::to_within(&endpoint, None, &Bounds::default(), held.runner())
            .await
            .expect("a lazy connection")
            .rpcs(&Time::runtime());
        let client = client_over(rpcs);
        let starting = tokio::spawn(async move { client.call(call).await });

        closed_under_a_queued_request(&held, &connections, &severed).await;

        let completion = crate::test_support::within_real_time("the call", starting)
            .await
            .expect("the task ends");
        assert_eq!(completion, Completion::Response(b"the response".to_vec()));
        let served = received.lock().expect("the test's own requests").clone();
        assert_eq!(
            served
                .iter()
                .map(|each| each.method.as_str())
                .collect::<Vec<_>>(),
            ["Invoke"],
            "the node ran the call once"
        );
        assert_eq!(
            connections.load(Ordering::SeqCst),
            2,
            "the one that closed and the fresh one"
        );
    }
}
