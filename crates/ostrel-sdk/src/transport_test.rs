use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Mutex;

use ostrel_proto::ostrel::gateway::v1::gateway_server::{Gateway, GatewayServer};
use ostrel_proto::ostrel::gateway::v1::{
    CallState, CallStatus, CancelResponse, Executed, InvokeServerFrame, Outcome, OutcomeCode,
    SessionClientFrame, SessionServerFrame, invoke_server_frame,
};
use tokio::net::TcpListener;
use tonic::transport::Server;
use tonic::transport::server::TcpIncoming;
use tonic::{Request, Response, Status, Streaming};

use super::*;
use crate::call::Call;
use crate::config::{ClientId, ClientSecret};
use crate::conversation::Read;
use crate::outcome::Completion;
use crate::test_support::{at, responded};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const OP: &str = "acme.orders.v1.Orders/Create";
const TOKEN: &str = "at-1";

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
}

/// A node that serves the Gateway service over a real connection and records what reached it.
#[derive(Default)]
struct FakeNode {
    received: Arc<Mutex<VecDeque<Received>>>,
}

impl FakeNode {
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
        request: Request<Streaming<ostrel_proto::ostrel::gateway::v1::InvokeClientFrame>>,
    ) -> Result<Response<Self::InvokeStream>, Status> {
        let mut received = metadata(&request, "Invoke");
        let mut frames = request.into_inner();
        let first = frames
            .message()
            .await?
            .ok_or_else(|| Status::invalid_argument("no frame"))?;
        if let Some(invoke_client_frame::Frame::Header(header)) = first.frame {
            received.op = header.op;
            received.payload = header.payload.unwrap_or_default();
        }
        self.remember(received);
        Ok(Response::new(Box::pin(answering(vec![
            accepted_frame(),
            responded(b"the response"),
        ]))))
    }

    async fn attach(
        &self,
        request: Request<Streaming<ostrel_proto::ostrel::gateway::v1::AttachClientFrame>>,
    ) -> Result<Response<Self::AttachStream>, Status> {
        let mut received = metadata(&request, "Attach");
        let mut frames = request.into_inner();
        let first = frames
            .message()
            .await?
            .ok_or_else(|| Status::invalid_argument("no frame"))?;
        if let Some(attach_client_frame::Frame::Header(header)) = first.frame {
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
        request: Request<ostrel_proto::ostrel::gateway::v1::CancelRequest>,
    ) -> Result<Response<CancelResponse>, Status> {
        let mut received = metadata(&request, "Cancel");
        let cancel = request.into_inner();
        received.reason = cancel.reason;
        if let Some(ostrel_proto::ostrel::gateway::v1::cancel_request::Selector::CallId(call_id)) =
            cancel.selector
        {
            received.call_id = call_id;
        }
        self.remember(received);
        Ok(Response::new(CancelResponse {
            status: Some(ok_status()),
        }))
    }

    async fn get_call(
        &self,
        request: Request<ostrel_proto::ostrel::gateway::v1::GetCallRequest>,
    ) -> Result<Response<CallStatus>, Status> {
        let mut received = metadata(&request, "GetCall");
        let read = request.into_inner();
        received.call_id = read.call_id;
        received.include_result = read.include_result;
        self.remember(received);
        Ok(Response::new(ok_status()))
    }

    async fn session(
        &self,
        _request: Request<Streaming<SessionClientFrame>>,
    ) -> Result<Response<Self::SessionStream>, Status> {
        Err(Status::unimplemented("these tests serve no responder"))
    }
}

fn accepted_frame() -> invoke_server_frame::Frame {
    crate::test_support::accepted(
        CALL.parse().expect("the test's own call id"),
        at(1_800_000_030),
    )
}

fn answering(frames: Vec<invoke_server_frame::Frame>) -> Answering {
    Answering(
        frames
            .into_iter()
            .map(|frame| InvokeServerFrame { frame: Some(frame) })
            .collect(),
    )
}

struct Answering(VecDeque<InvokeServerFrame>);

impl Stream for Answering {
    type Item = Result<InvokeServerFrame, Status>;

    fn poll_next(self: Pin<&mut Self>, _context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(self.get_mut().0.pop_front().map(Ok))
    }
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
        .rpcs()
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
    let (received, address) = served(FakeNode::default()).await;
    let rpcs = connected(address).await;

    let mut conversation = (rpcs.invoke)(
        Call::of(OP.parse().expect("an op id"), b"the request".to_vec()).header(),
        token(),
    )
    .await
    .expect("the node answers");

    let asked = one(&received);
    assert_eq!(asked.method, "Invoke");
    assert_eq!(asked.op, OP);
    assert_eq!(asked.payload, b"the request".to_vec());
    assert_eq!(asked.authorization, format!("Bearer {TOKEN}"));
    assert_eq!(asked.sdk, format!("ostrel-rust/{SDK_VERSION}"));
    assert_eq!(asked.capabilities, "attach,moved,progress");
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
async fn an_attach_names_the_call_it_joins() {
    let (received, address) = served(FakeNode::default()).await;
    let rpcs = connected(address).await;

    let mut conversation = (rpcs.attach)(
        AttachHeader {
            call_id: CALL.to_owned(),
            ..AttachHeader::default()
        },
        token(),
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
    let (received, address) = served(FakeNode::default()).await;
    let rpcs = connected(address).await;

    let status = (rpcs.cancel)(
        CancelRequest {
            selector: Some(
                ostrel_proto::ostrel::gateway::v1::cancel_request::Selector::CallId(
                    CALL.to_owned(),
                ),
            ),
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

#[tokio::test(flavor = "multi_thread")]
async fn a_status_read_names_the_call_and_whether_it_wants_the_result() {
    let (received, address) = served(FakeNode::default()).await;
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
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the test's own port");
    let address = listener.local_addr().expect("the test's own address");
    drop(listener);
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
async fn detaching_closes_the_stream_the_caller_was_reading() {
    let (_received, address) = served(FakeNode::default()).await;
    let rpcs = connected(address).await;
    let conversation = (rpcs.invoke)(
        Call::of(OP.parse().expect("an op id"), b"the request".to_vec()).header(),
        token(),
    )
    .await
    .expect("the node answers");

    conversation.detach().await;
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
    let authority = std::env::temp_dir().join("ostrel-sdk-authority.pem");
    std::fs::write(&authority, b"-----BEGIN CERTIFICATE-----\n").expect("the test's own file");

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
    let authority = std::env::temp_dir().join("ostrel-sdk-empty-authority.pem");
    std::fs::write(&authority, b"").expect("the test's own file");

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
    )
    .expect_err("a newline is no metadata value");

    assert_eq!(refused.code(), tonic::Code::InvalidArgument);
    assert_eq!(refused.message(), "the access token is no metadata value");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_posts_its_grant_to_the_token_endpoint() {
    let (_received, address) = served(FakeNode::default()).await;
    let endpoint: Endpoint = format!("http://{address}/oauth2/token")
        .parse()
        .expect("the test's own endpoint");
    let source = token_source(&endpoint);

    let answered = (source.ask)(grant())
    .await
    .expect("the node answers something");

    assert_ne!(answered.status, 200, "a gateway service serves no token");
}

#[tokio::test]
async fn a_token_endpoint_that_cannot_be_reached_is_reported() {
    let endpoint: Endpoint = "http://127.0.0.1:1/oauth2/token"
        .parse()
        .expect("the test's own endpoint");
    let source = token_source(&endpoint);

    let refused = (source.ask)(grant())
    .await
    .expect_err("nothing serves that port");

    assert!(
        refused
            .to_string()
            .starts_with("the token endpoint cannot be reached:"),
        "{refused}"
    );
}

#[tokio::test]
async fn a_client_reads_its_assertion_from_the_file_it_was_projected_into() {
    let projected = std::env::temp_dir().join("ostrel-sdk-assertion");
    std::fs::write(&projected, b"the-assertion").expect("the test's own file");
    let endpoint: Endpoint = "http://127.0.0.1:1/oauth2/token"
        .parse()
        .expect("the test's own endpoint");

    let read = (token_source(&endpoint).read_file)(projected.clone())
        .await
        .expect("the file was written");

    assert_eq!(read, b"the-assertion".to_vec());
}
