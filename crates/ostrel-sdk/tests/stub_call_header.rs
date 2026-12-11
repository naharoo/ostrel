//! What a call of a generated client writes in the header of its `Invoke` stream, read from the node's side of a
//! real connection.

use std::error::Error;
use std::future::IntoFuture;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ostrel_proto::ostrel::gateway::v1::gateway_server::{Gateway, GatewayServer};
use ostrel_proto::ostrel::gateway::v1::{
    Accepted, AttachClientFrame, CallStatus, CancelRequest, CancelResponse, Executed, Final,
    GetCallRequest, InvokeClientFrame, InvokeServerFrame, Outcome, OutcomeCode, SessionClientFrame,
    SessionServerFrame, invoke_client_frame, invoke_server_frame,
};
use ostrel_sdk::{Client, ClientId, ClientSecret, Config, Credentials};
use ostrel_testkit::example_contract::{
    CONTENT_HASH, DESCRIPTOR_SET, NoticesClient, OrdersClient, PACKAGE, pb,
};
use ostrel_testkit::node::Node as TestNode;
use ostrel_testkit::stall::{PATIENCE, within};
use tokio::net::TcpListener;
use tonic::transport::Server;
use tonic::transport::server::TcpIncoming;
use tonic::{Request, Response, Status, Streaming};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";

type Frames<T> = Pin<Box<dyn futures_core::Stream<Item = Result<T, Status>> + Send>>;

struct Fake(Arc<Node>);

#[derive(Default)]
struct Node {
    headers: Mutex<Vec<(String, String)>>,
}

#[tonic::async_trait]
impl Gateway for Fake {
    type InvokeStream = Frames<InvokeServerFrame>;
    type AttachStream = Frames<InvokeServerFrame>;
    type SessionStream = Frames<SessionServerFrame>;

    async fn invoke(
        &self,
        request: Request<Streaming<InvokeClientFrame>>,
    ) -> Result<Response<Self::InvokeStream>, Status> {
        let mut frames = request.into_inner();
        let Some(invoke_client_frame::Frame::Header(header)) =
            frames.message().await?.and_then(|first| first.frame)
        else {
            return Err(Status::invalid_argument("no header"));
        };
        self.0
            .headers
            .lock()
            .map_err(|_poisoned| Status::internal("the headers are poisoned"))?
            .push((header.op, header.descriptor_hash));
        let deadline = std::time::SystemTime::now() + Duration::from_secs(60);
        let answer = [
            invoke_server_frame::Frame::Accepted(Accepted {
                call_id: CALL.to_owned(),
                deadline: Some(deadline.into()),
                ..Accepted::default()
            }),
            invoke_server_frame::Frame::Final(Final {
                outcome: Some(Outcome {
                    code: OutcomeCode::Ok.into(),
                    executed: Executed::Yes.into(),
                    attempts: 1,
                    ..Outcome::default()
                }),
                payload: Vec::new(),
                branches: Vec::new(),
            }),
        ];
        Ok(Response::new(Box::pin(answering(answer))))
    }

    async fn attach(
        &self,
        _request: Request<Streaming<AttachClientFrame>>,
    ) -> Result<Response<Self::AttachStream>, Status> {
        Err(Status::unimplemented("no attach"))
    }

    async fn cancel(
        &self,
        _request: Request<CancelRequest>,
    ) -> Result<Response<CancelResponse>, Status> {
        Err(Status::unimplemented("no cancel"))
    }

    async fn get_call(
        &self,
        _request: Request<GetCallRequest>,
    ) -> Result<Response<CallStatus>, Status> {
        Err(Status::unimplemented("no status"))
    }

    async fn session(
        &self,
        _request: Request<Streaming<SessionClientFrame>>,
    ) -> Result<Response<Self::SessionStream>, Status> {
        Err(Status::unimplemented("no session"))
    }
}

fn answering(frames: [invoke_server_frame::Frame; 2]) -> Frames<InvokeServerFrame> {
    struct Answer(std::collections::VecDeque<InvokeServerFrame>);
    impl futures_core::Stream for Answer {
        type Item = Result<InvokeServerFrame, Status>;
        fn poll_next(
            mut self: Pin<&mut Self>,
            _context: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Self::Item>> {
            std::task::Poll::Ready(self.0.pop_front().map(Ok))
        }
    }
    Box::pin(Answer(
        frames
            .into_iter()
            .map(|frame| InvokeServerFrame { frame: Some(frame) })
            .collect(),
    ))
}

async fn tokens() -> std::io::Result<std::net::SocketAddr> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let endpoint = axum::Router::new().route(
        "/oauth2/token",
        axum::routing::post(|| async {
            r#"{"access_token": "at-1", "token_type": "Bearer", "expires_in": 900}"#
        }),
    );
    tokio::spawn(async move {
        let _served = axum::serve(listener, endpoint).await;
    });
    Ok(address)
}

/// A client of the fake node, which records the op and the descriptor hash of every `Invoke` header.
async fn client_of_the_fake_node(node: &Arc<Node>) -> Result<Client, Box<dyn Error>> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let gateway = listener.local_addr()?;
    let served = Arc::clone(node);
    tokio::spawn(async move {
        let _served = Server::builder()
            .add_service(GatewayServer::new(Fake(served)))
            .serve_with_incoming(TcpIncoming::from(listener))
            .await;
    });
    let token_endpoint = tokens().await?;
    let config = Config::new(
        format!("http://{gateway}").parse()?,
        Credentials::ClientSecret {
            client_id: "billing".parse::<ClientId>()?,
            secret: ClientSecret::try_from("s3cr3t".to_owned())?,
        },
    )
    .with_token_endpoint(format!("http://{token_endpoint}/oauth2/token").parse()?);
    Ok(Client::connect(&config).await?)
}

/// The content hash a real node stores for the revision it is pushed the example contract as, which its
/// answer to the push names: `revision 1 (<hash>): first revision`.
async fn hash_a_node_stores_for_the_pushed_revision() -> Result<String, Box<dyn Error>> {
    let node = TestNode::start().await?;
    let answered = node.push(PACKAGE, DESCRIPTOR_SET).await?;
    node.shutdown().await?;
    let hash = answered
        .strip_prefix("revision 1 (")
        .and_then(|rest| rest.split_once("): first revision"))
        .map(|(hash, _rest)| hash.to_owned())
        .ok_or_else(|| {
            format!("the push answered neither a first revision nor its hash: {answered}")
        })?;
    Ok(hash)
}

fn recorded(node: &Node) -> Vec<(String, String)> {
    node.headers
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_unary_call_of_a_generated_client_carries_the_hash_a_node_stores_for_the_pushed_revision()
-> Result<(), Box<dyn Error>> {
    let node = Arc::new(Node::default());
    let client = client_of_the_fake_node(&node).await?;
    let stored = hash_a_node_stores_for_the_pushed_revision().await?;

    let request = pb::CancelOrderRequest {
        order_id: "o-1".to_owned(),
    };
    within(
        "the call",
        PATIENCE,
        OrdersClient::new(&client).r#move(request).into_future(),
    )
    .await??;

    assert_eq!(
        recorded(&node),
        [("acme.orders.v1.Orders/Move".to_owned(), stored)]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broadcast_call_of_a_generated_client_carries_the_hash_a_node_stores_for_the_pushed_revision()
-> Result<(), Box<dyn Error>> {
    let node = Arc::new(Node::default());
    let client = client_of_the_fake_node(&node).await?;
    let stored = hash_a_node_stores_for_the_pushed_revision().await?;

    within(
        "the call",
        PATIENCE,
        NoticesClient::new(&client)
            .announce(pb::Total::default())
            .collect(),
    )
    .await??;

    assert_eq!(
        recorded(&node),
        [("acme.orders.v1.Notices/Announce".to_owned(), stored)]
    );
    Ok(())
}

#[test]
fn the_hash_the_stubs_embed_is_the_content_hash_of_the_contract() -> Result<(), Box<dyn Error>> {
    let compiled_from: ostrel_sdk::ContentHash = CONTENT_HASH.parse()?;

    assert_eq!(compiled_from.as_str(), CONTENT_HASH);
    Ok(())
}
