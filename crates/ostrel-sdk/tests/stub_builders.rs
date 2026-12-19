//! What the builders of a generated call take and refuse: plain values, checked when the call is awaited, read
//! from the node's side of a real connection.

use std::error::Error;
use std::future::IntoFuture;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ostrel_contract_fixtures::example_contract::{
    NoticesAnnounceCall, NoticesClient, OrdersClient, OrdersMoveCall, pb,
};
use ostrel_gateway_proto::ostrel::gateway::v1::gateway_server::{Gateway, GatewayServer};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Accepted, AttachClientFrame, CallHeader, CallStatus, CancelRequest, CancelResponse, Executed,
    Final, GetCallRequest, InvokeClientFrame, InvokeServerFrame, Outcome, OutcomeCode,
    SessionClientFrame, SessionServerFrame, invoke_client_frame, invoke_server_frame,
};
use ostrel_sdk::{CallError, Client, ClientId, ClientSecret, Config, Credentials, Interruption};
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
    headers: Mutex<Vec<CallHeader>>,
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
            .push(header);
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

async fn connected() -> Result<(Client, Arc<Node>), Box<dyn Error>> {
    let node = Arc::new(Node::default());
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let gateway = listener.local_addr()?;
    let served = Arc::clone(&node);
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
    Ok((Client::connect(&config).await?, node))
}

fn read(node: &Node) -> Result<Vec<CallHeader>, Box<dyn Error>> {
    Ok(node
        .headers
        .lock()
        .map_err(|_poisoned| "the headers are poisoned")?
        .clone())
}

fn request() -> pb::CancelOrderRequest {
    pb::CancelOrderRequest {
        order_id: "o-1".to_owned(),
    }
}

/// The call is refused with the sdk's invalid-request interruption, and nothing of it reaches the node: a valid
/// call made after it is the only one the node has read.
async fn assert_refused_before_sending(
    tighten: impl FnOnce(OrdersMoveCall) -> OrdersMoveCall,
    detail: &str,
) -> Result<(), Box<dyn Error>> {
    let (client, node) = connected().await?;
    let refused = tighten(OrdersClient::new(&client).r#move(request()));
    let ended = within("the refused call", PATIENCE, refused.into_future()).await?;
    let Err(CallError::Ostrel(failure)) = ended else {
        return Err(format!("the call was not refused: {ended:?}").into());
    };
    match failure.interruption() {
        Some(Interruption::InvalidRequest { detail: given }) => assert_eq!(given, detail),
        other => return Err(format!("the call ended with {other:?}").into()),
    }
    within(
        "the valid call",
        PATIENCE,
        OrdersClient::new(&client).r#move(request()).into_future(),
    )
    .await??;
    let headers = read(&node)?;
    assert_eq!(headers.len(), 1);
    assert_eq!(headers.first().map(|header| header.timeout), Some(None));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_user_token_ends_the_call_before_it_is_sent() -> Result<(), Box<dyn Error>> {
    assert_refused_before_sending(
        |call| call.on_behalf_of(""),
        "the user token of the call is not valid: a user token is empty",
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_user_token_with_whitespace_ends_the_call_before_it_is_sent() -> Result<(), Box<dyn Error>>
{
    assert_refused_before_sending(
        |call| call.on_behalf_of("a b"),
        "the user token of the call is not valid: a user token contains whitespace",
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_timeout_of_no_time_ends_the_call_before_it_is_sent() -> Result<(), Box<dyn Error>> {
    assert_refused_before_sending(
        |call| call.timeout(Duration::ZERO),
        "the timeout of the call is not valid: a call timeout must be longer than no time at all",
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_timeout_too_long_for_a_protobuf_duration_ends_the_call_before_it_is_sent()
-> Result<(), Box<dyn Error>> {
    assert_refused_before_sending(
        |call| call.timeout(Duration::MAX),
        "the timeout of the call is not valid: a call timeout must be short enough to travel as a protobuf duration",
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_metadata_name_ends_the_call_before_it_is_sent() -> Result<(), Box<dyn Error>> {
    assert_refused_before_sending(
        |call| call.metadata("", "eu"),
        "the metadata name of the call is not valid: a metadata name is empty",
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_uppercase_metadata_name_ends_the_call_before_it_is_sent() -> Result<(), Box<dyn Error>>
{
    assert_refused_before_sending(
        |call| call.metadata("X-Region", "eu"),
        "the metadata name of the call is not valid: a metadata name must be lowercase",
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reserved_metadata_name_ends_the_call_before_it_is_sent() -> Result<(), Box<dyn Error>> {
    assert_refused_before_sending(
        |call| call.metadata("ostrel-region", "eu"),
        "the metadata name of the call is not valid: the name is one Ostrel keeps for itself and never forwards",
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_invalid_value_names_the_refusal_when_several_are_invalid()
-> Result<(), Box<dyn Error>> {
    assert_refused_before_sending(
        |call| {
            call.metadata("", "eu")
                .on_behalf_of("")
                .timeout(Duration::ZERO)
        },
        "the user token of the call is not valid: a user token is empty",
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn valid_plain_values_reach_the_node_in_the_header_of_the_call() -> Result<(), Box<dyn Error>>
{
    let (client, node) = connected().await?;

    within(
        "the call",
        PATIENCE,
        OrdersClient::new(&client)
            .r#move(request())
            .on_behalf_of("user.jwt")
            .timeout(Duration::from_secs(10))
            .metadata("x-ostrel-meta-region", "eu")
            .into_future(),
    )
    .await??;

    let headers = read(&node)?;
    let [header] = headers.as_slice() else {
        return Err(format!("the node read {} headers", headers.len()).into());
    };
    assert_eq!(header.on_behalf_of, "user.jwt");
    assert_eq!(
        header.timeout,
        Some(prost_types::Duration {
            seconds: 10,
            nanos: 0
        })
    );
    assert_eq!(
        headers[0]
            .metadata
            .get("x-ostrel-meta-region")
            .map(String::as_str),
        Some("eu")
    );
    Ok(())
}

/// The values that make a call invalid, and what the refusal says of each.
const INVALID_VALUES: [(&str, &str); 3] = [
    (
        "a user token that is empty",
        "the user token of the call is not valid: a user token is empty",
    ),
    (
        "a timeout of no time",
        "the timeout of the call is not valid: a call timeout must be longer than no time at all",
    ),
    (
        "a reserved metadata name",
        "the metadata name of the call is not valid: the name is one Ostrel keeps for itself and never forwards",
    ),
];

fn made_invalid_by<Call>(
    case: &str,
    call: Call,
    on_behalf_of: impl FnOnce(Call, &str) -> Call,
    timeout: impl FnOnce(Call, Duration) -> Call,
    metadata: impl FnOnce(Call, &str, &str) -> Call,
) -> Call {
    match case {
        "a user token that is empty" => on_behalf_of(call, ""),
        "a timeout of no time" => timeout(call, Duration::ZERO),
        _ => metadata(call, "ostrel-region", "eu"),
    }
}

fn the_detail_of(failure: &ostrel_sdk::Failure) -> Result<&str, Box<dyn Error>> {
    match failure.interruption() {
        Some(Interruption::InvalidRequest { detail }) => Ok(detail),
        other => Err(format!("the call ended with {other:?}").into()),
    }
}

fn notices_request() -> pb::Total {
    pb::Total::default()
}

fn announce_made_invalid(case: &str, call: NoticesAnnounceCall) -> NoticesAnnounceCall {
    made_invalid_by(
        case,
        call,
        NoticesAnnounceCall::on_behalf_of,
        NoticesAnnounceCall::timeout,
        NoticesAnnounceCall::metadata,
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_started_call_with_an_invalid_value_is_refused_before_anything_is_sent()
-> Result<(), Box<dyn Error>> {
    for (case, detail) in INVALID_VALUES {
        let (client, node) = connected().await?;
        let call = made_invalid_by(
            case,
            OrdersClient::new(&client).r#move(request()),
            OrdersMoveCall::on_behalf_of,
            OrdersMoveCall::timeout,
            OrdersMoveCall::metadata,
        );

        let refused = within("the refused start", PATIENCE, call.start()).await?;
        within(
            "the valid start",
            PATIENCE,
            OrdersClient::new(&client).r#move(request()).start(),
        )
        .await??;

        let Err(CallError::Ostrel(failure)) = refused else {
            return Err(format!("{case}: the start was not refused: {refused:?}").into());
        };
        assert_eq!(the_detail_of(&failure)?, detail, "{case}");
        assert_eq!(
            read(&node)?.len(),
            1,
            "{case}: only the valid start was sent"
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_branches_of_a_broadcast_with_an_invalid_value_are_refused_before_anything_is_sent()
-> Result<(), Box<dyn Error>> {
    for (case, detail) in INVALID_VALUES {
        let (client, node) = connected().await?;
        let call = announce_made_invalid(
            case,
            NoticesClient::new(&client).announce(notices_request()),
        );

        let refused = within("the refused branches", PATIENCE, call.branches()).await?;
        within(
            "the valid branches",
            PATIENCE,
            NoticesClient::new(&client)
                .announce(notices_request())
                .branches(),
        )
        .await??;

        let Err(CallError::Ostrel(failure)) = refused else {
            return Err(format!("{case}: the branches were not refused").into());
        };
        assert_eq!(the_detail_of(&failure)?, detail, "{case}");
        assert_eq!(
            read(&node)?.len(),
            1,
            "{case}: only the valid call was sent"
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_collection_of_a_broadcast_with_an_invalid_value_is_refused_before_anything_is_sent()
-> Result<(), Box<dyn Error>> {
    for (case, detail) in INVALID_VALUES {
        let (client, node) = connected().await?;
        let call = announce_made_invalid(
            case,
            NoticesClient::new(&client).announce(notices_request()),
        );

        let refused = within("the refused collection", PATIENCE, call.collect()).await?;
        within(
            "the valid branches",
            PATIENCE,
            NoticesClient::new(&client)
                .announce(notices_request())
                .branches(),
        )
        .await??;

        let Err(failed) = refused else {
            return Err(format!("{case}: the collection was not refused").into());
        };
        let (error, branches) = failed.into_parts();
        let CallError::Ostrel(failure) = error else {
            return Err(format!("{case}: the collection failed with {error:?}").into());
        };
        assert_eq!(the_detail_of(&failure)?, detail, "{case}");
        assert!(
            branches.is_empty(),
            "{case}: no branch of a call that was never sent"
        );
        assert_eq!(
            read(&node)?.len(),
            1,
            "{case}: only the valid call was sent"
        );
    }
    Ok(())
}
