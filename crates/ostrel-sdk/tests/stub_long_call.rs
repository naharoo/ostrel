//! A generated call that is started: the typed handle it answers with, the typed attachment to a call that is
//! running, and what each refuses, read from the node's side of a real connection.

use std::error::Error;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime};

use ostrel_contract_fixtures::example_contract::{
    OrdersClient, OrdersCreateAttachment, OrdersCreateError, OrdersCreateHandle,
    OrdersMoveAttachment, pb,
};
use ostrel_gateway_proto::ostrel::gateway::v1::gateway_server::{Gateway, GatewayServer};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Accepted, AppError, AttachClientFrame, AttachHeader, CallHeader, CallState, CallStatus,
    CancelRequest, CancelResponse, Executed, Final, GetCallRequest, InvokeClientFrame,
    InvokeServerFrame, Outcome, OutcomeCode, Progress, SessionClientFrame, SessionServerFrame,
    attach_client_frame, cancel_request, invoke_client_frame, invoke_server_frame,
};
use ostrel_sdk::identifiers::CallId;
use ostrel_sdk::{
    CallError, CancelError, Client, ClientId, ClientSecret, Config, Credentials,
    Executed as SdkExecuted, Interruption, OutcomeCode as SdkOutcomeCode, ProtocolViolation,
};
use ostrel_testkit::stall::{PATIENCE, within};
use prost::Message as _;
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::sync::mpsc::{Receiver, UnboundedReceiver, UnboundedSender, channel, unbounded_channel};
use tonic::transport::Server;
use tonic::transport::server::TcpIncoming;
use tonic::{Request, Response, Status, Streaming};

const CALL: &str = "c_0192f8a4-7b3c-7d2e-9f10-1a2b3c4d5e6f";
const CREATE: &str = "acme.orders.v1.Orders/Create";

type Frames<T> = Pin<Box<dyn futures_core::Stream<Item = Result<T, Status>> + Send>>;

/// What the node answers a stream with: the frames it sends at once, and those it sends when the test
/// releases it.
#[derive(Clone, Default)]
struct Script {
    at_once: Vec<invoke_server_frame::Frame>,
    after_release: Vec<invoke_server_frame::Frame>,
}

struct Fake(Arc<Node>);

struct Node {
    script: Mutex<Script>,
    release: Notify,
    headers: Mutex<Vec<CallHeader>>,
    attaches: Mutex<Vec<AttachHeader>>,
    cancels: Mutex<Vec<CancelRequest>>,
    client_frames: UnboundedSender<&'static str>,
}

struct Delivered(Receiver<InvokeServerFrame>);

impl futures_core::Stream for Delivered {
    type Item = Result<InvokeServerFrame, Status>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.poll_recv(context).map(|frame| frame.map(Ok))
    }
}

impl Node {
    fn answer(self: &Arc<Self>) -> Frames<InvokeServerFrame> {
        let script = self.script.lock().map_or_default(|script| script.clone());
        let (frames, delivered) = channel(16);
        let node = Arc::clone(self);
        tokio::spawn(async move {
            for frame in script.at_once {
                let _sent = frames.send(InvokeServerFrame { frame: Some(frame) }).await;
            }
            node.release.notified().await;
            for frame in script.after_release {
                let _sent = frames.send(InvokeServerFrame { frame: Some(frame) }).await;
            }
        });
        Box::pin(Delivered(delivered))
    }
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
        let seen = self.0.client_frames.clone();
        tokio::spawn(async move {
            while let Ok(Some(frame)) = frames.message().await {
                if let Some(invoke_client_frame::Frame::Detach(_)) = frame.frame {
                    let _sent = seen.send("detach");
                }
            }
        });
        Ok(Response::new(self.0.answer()))
    }

    async fn attach(
        &self,
        request: Request<Streaming<AttachClientFrame>>,
    ) -> Result<Response<Self::AttachStream>, Status> {
        let mut frames = request.into_inner();
        let Some(attach_client_frame::Frame::Header(header)) =
            frames.message().await?.and_then(|first| first.frame)
        else {
            return Err(Status::invalid_argument("no header"));
        };
        self.0
            .attaches
            .lock()
            .map_err(|_poisoned| Status::internal("the attaches are poisoned"))?
            .push(header);
        Ok(Response::new(self.0.answer()))
    }

    async fn cancel(
        &self,
        request: Request<CancelRequest>,
    ) -> Result<Response<CancelResponse>, Status> {
        self.0
            .cancels
            .lock()
            .map_err(|_poisoned| Status::internal("the cancels are poisoned"))?
            .push(request.into_inner());
        Ok(Response::new(CancelResponse {
            status: Some(CallStatus {
                call_id: CALL.to_owned(),
                op: CREATE.to_owned(),
                state: CallState::Running.into(),
                cancel_requested: true,
                deadline: Some((SystemTime::now() + Duration::from_secs(60)).into()),
                ..CallStatus::default()
            }),
        }))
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

struct Connected {
    client: Client,
    node: Arc<Node>,
    client_frames: UnboundedReceiver<&'static str>,
}

async fn connected(script: Script) -> Result<Connected, Box<dyn Error>> {
    let (client_frames_sent, client_frames) = unbounded_channel();
    let node = Arc::new(Node {
        script: Mutex::new(script),
        release: Notify::new(),
        headers: Mutex::default(),
        attaches: Mutex::default(),
        cancels: Mutex::default(),
        client_frames: client_frames_sent,
    });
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
    Ok(Connected {
        client: Client::connect(&config).await?,
        node,
        client_frames,
    })
}

fn accepted() -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Accepted(Accepted {
        call_id: CALL.to_owned(),
        deadline: Some((SystemTime::now() + Duration::from_secs(60)).into()),
        ..Accepted::default()
    })
}

fn ended_with(
    code: OutcomeCode,
    payload: Vec<u8>,
    app_error: Option<AppError>,
) -> invoke_server_frame::Frame {
    invoke_server_frame::Frame::Final(Final {
        outcome: Some(Outcome {
            code: code.into(),
            executed: Executed::Yes.into(),
            attempts: 1,
            app_error,
            ..Outcome::default()
        }),
        payload,
        branches: Vec::new(),
    })
}

fn answered_with(response: &pb::CreateOrderResponse) -> invoke_server_frame::Frame {
    ended_with(OutcomeCode::Ok, response.encode_to_vec(), None)
}

fn insufficient_stock() -> pb::InsufficientStock {
    pb::InsufficientStock {
        sku: "sku-7".to_owned(),
        available: 2,
    }
}

fn declared_insufficient_stock() -> invoke_server_frame::Frame {
    ended_with(
        OutcomeCode::AppError,
        Vec::new(),
        Some(AppError {
            r#type: "acme.orders.v1.InsufficientStock".to_owned(),
            payload: insufficient_stock().encode_to_vec(),
            retryable: false,
            message: "short".to_owned(),
        }),
    )
}

fn created() -> pb::CreateOrderResponse {
    pb::CreateOrderResponse {
        order_id: "o-9".to_owned(),
    }
}

fn create_request() -> pb::CreateOrderRequest {
    pb::CreateOrderRequest {
        order_id: "o-1".to_owned(),
        ..pb::CreateOrderRequest::default()
    }
}

/// A call the node accepts and holds until the test releases it with the answer.
fn held_then(answer: invoke_server_frame::Frame) -> Script {
    Script {
        at_once: vec![accepted()],
        after_release: vec![answer],
    }
}

fn cancels(node: &Node) -> Result<Vec<CancelRequest>, Box<dyn Error>> {
    Ok(node
        .cancels
        .lock()
        .map_err(|_poisoned| "the cancels are poisoned")?
        .clone())
}

fn call_id() -> Result<CallId, Box<dyn Error>> {
    Ok(CALL.parse()?)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_started_call_hands_over_a_handle_that_names_the_call_the_node_accepted()
-> Result<(), Box<dyn Error>> {
    let node = connected(held_then(answered_with(&created()))).await?;

    let handle = within(
        "the start",
        PATIENCE,
        OrdersClient::new(&node.client)
            .create(create_request())
            .start(),
    )
    .await??;

    assert_eq!(handle.call_id(), call_id()?);
    assert_eq!(
        node.node
            .headers
            .lock()
            .map_err(|_poisoned| "the headers are poisoned")?
            .iter()
            .map(|header| header.op.clone())
            .collect::<Vec<_>>(),
        [CREATE]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_result_of_a_started_call_is_the_response_of_its_op() -> Result<(), Box<dyn Error>> {
    let node = connected(held_then(answered_with(&created()))).await?;
    let handle = within(
        "the start",
        PATIENCE,
        OrdersClient::new(&node.client)
            .create(create_request())
            .start(),
    )
    .await??;

    node.node.release.notify_one();
    let response = within("the result", PATIENCE, handle.result()).await??;

    assert_eq!(response, created());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_result_of_a_started_call_carries_the_error_its_op_declares()
-> Result<(), Box<dyn Error>> {
    let node = connected(held_then(declared_insufficient_stock())).await?;
    let handle = within(
        "the start",
        PATIENCE,
        OrdersClient::new(&node.client)
            .create(create_request())
            .start(),
    )
    .await??;

    node.node.release.notify_one();
    let ended = within("the result", PATIENCE, handle.result()).await?;

    let Err(CallError::App(declared)) = ended else {
        return Err(format!("the call did not end with a declared error: {ended:?}").into());
    };
    assert!(matches!(
        declared.error(),
        OrdersCreateError::InsufficientStock(stock) if *stock == insufficient_stock()
    ));
    assert_eq!(declared.message(), "short");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_result_of_a_started_call_that_the_node_ended_without_a_response_names_how()
-> Result<(), Box<dyn Error>> {
    let node = connected(held_then(ended_with(
        OutcomeCode::DeadlineExceeded,
        Vec::new(),
        None,
    )))
    .await?;
    let handle = within(
        "the start",
        PATIENCE,
        OrdersClient::new(&node.client)
            .create(create_request())
            .start(),
    )
    .await??;

    node.node.release.notify_one();
    let ended = within("the result", PATIENCE, handle.result()).await?;

    let Err(CallError::Ostrel(failure)) = ended else {
        return Err(format!("the call did not end with a failure: {ended:?}").into());
    };
    assert_eq!(failure.code(), SdkOutcomeCode::DeadlineExceeded);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_progress_of_a_started_call_reaches_the_observer_given_to_the_call()
-> Result<(), Box<dyn Error>> {
    let script = Script {
        at_once: vec![accepted()],
        after_release: vec![
            invoke_server_frame::Frame::Progress(Progress {
                percent: Some(40),
                message: "packing".to_owned(),
                at: None,
            }),
            answered_with(&created()),
        ],
    };
    let node = connected(script).await?;
    let reports = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&reports);
    let handle = within(
        "the start",
        PATIENCE,
        OrdersClient::new(&node.client)
            .create(create_request())
            .on_progress(move |report| {
                if let Ok(mut reports) = observed.lock() {
                    reports.push((report.percent(), report.message().to_owned()));
                }
            })
            .start(),
    )
    .await??;

    node.node.release.notify_one();
    within("the result", PATIENCE, handle.result()).await??;

    assert_eq!(
        *reports
            .lock()
            .map_err(|_poisoned| "the reports are poisoned")?,
        [(Some(40), "packing".to_owned())]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_started_call_is_cancelled_with_the_reason_as_text() -> Result<(), Box<dyn Error>> {
    let node = connected(held_then(answered_with(&created()))).await?;
    let handle = within(
        "the start",
        PATIENCE,
        OrdersClient::new(&node.client)
            .create(create_request())
            .start(),
    )
    .await??;

    let snapshot = within("the cancel", PATIENCE, handle.cancel("user aborted")).await??;

    assert_eq!(snapshot.call_id(), call_id()?);
    assert_eq!(
        cancels(&node.node)?,
        [CancelRequest {
            selector: Some(cancel_request::Selector::CallId(CALL.to_owned())),
            reason: "user aborted".to_owned(),
            on_behalf_of: String::new(),
        }]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reason_of_the_longest_length_is_sent_and_a_longer_one_is_refused_before_anything_is_sent()
-> Result<(), Box<dyn Error>> {
    let node = connected(held_then(answered_with(&created()))).await?;
    let handle = within(
        "the start",
        PATIENCE,
        OrdersClient::new(&node.client)
            .create(create_request())
            .start(),
    )
    .await??;
    let longest = "r".repeat(256);

    let refused = within("the long cancel", PATIENCE, handle.cancel(&"r".repeat(257))).await?;
    within("the longest cancel", PATIENCE, handle.cancel(&longest)).await??;

    assert!(matches!(
        refused,
        Err(CancelError::InvalidReason(error)) if error.to_string()
            == "a cancel reason has 257 characters, more than 256"
    ));
    assert_eq!(
        cancels(&node.node)?
            .into_iter()
            .map(|request| request.reason)
            .collect::<Vec<_>>(),
        [longest]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_started_call_that_is_detached_tells_the_node_and_keeps_running()
-> Result<(), Box<dyn Error>> {
    let mut node = connected(held_then(answered_with(&created()))).await?;
    let handle = within(
        "the start",
        PATIENCE,
        OrdersClient::new(&node.client)
            .create(create_request())
            .start(),
    )
    .await??;

    within("the detach", PATIENCE, handle.detach()).await?;
    let seen = within("the detach frame", PATIENCE, node.client_frames.recv()).await?;

    assert_eq!(seen, Some("detach"));
    assert_eq!(cancels(&node.node)?, []);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_idempotency_key_refuses_the_start_before_anything_is_sent()
-> Result<(), Box<dyn Error>> {
    let node = connected(held_then(answered_with(&created()))).await?;
    let orders = OrdersClient::new(&node.client);

    let refused = within(
        "the refused start",
        PATIENCE,
        orders.create(pb::CreateOrderRequest::default()).start(),
    )
    .await?;
    within(
        "the valid start",
        PATIENCE,
        orders.create(create_request()).start(),
    )
    .await??;

    let Err(CallError::Ostrel(failure)) = refused else {
        return Err(format!("the start was not refused: {refused:?}").into());
    };
    assert!(matches!(
        failure.interruption(),
        Some(Interruption::InvalidRequest { detail })
            if detail == "the idempotency key field `order_id` of `acme.orders.v1.Orders/Create` is empty"
    ));
    assert_eq!(
        node.node
            .headers
            .lock()
            .map_err(|_poisoned| "the headers are poisoned")?
            .len(),
        1
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invalid_user_token_refuses_the_start_before_anything_is_sent()
-> Result<(), Box<dyn Error>> {
    let node = connected(held_then(answered_with(&created()))).await?;
    let orders = OrdersClient::new(&node.client);

    let refused = within(
        "the refused start",
        PATIENCE,
        orders.create(create_request()).on_behalf_of("").start(),
    )
    .await?;
    within(
        "the valid start",
        PATIENCE,
        orders.create(create_request()).start(),
    )
    .await??;

    let Err(CallError::Ostrel(failure)) = refused else {
        return Err(format!("the start was not refused: {refused:?}").into());
    };
    assert!(matches!(
        failure.interruption(),
        Some(Interruption::InvalidRequest { detail })
            if detail == "the user token of the call is not valid: a user token is empty"
    ));
    assert_eq!(
        node.node
            .headers
            .lock()
            .map_err(|_poisoned| "the headers are poisoned")?
            .len(),
        1
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_call_is_attached_by_its_id_and_waited_on_as_the_op_types_it()
-> Result<(), Box<dyn Error>> {
    let node = connected(held_then(answered_with(&created()))).await?;

    let attachment = within(
        "the attach",
        PATIENCE,
        OrdersClient::new(&node.client).attach_create(call_id()?),
    )
    .await??;
    let OrdersCreateAttachment::Running(handle) = attachment else {
        return Err(format!("the call was not running: {attachment:?}").into());
    };
    node.node.release.notify_one();
    let response = within("the result", PATIENCE, handle.result()).await??;

    assert_eq!(response, created());
    assert_eq!(
        node.node
            .attaches
            .lock()
            .map_err(|_poisoned| "the attaches are poisoned")?
            .iter()
            .map(|header| header.call_id.clone())
            .collect::<Vec<_>>(),
        [CALL]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_typed_attach_names_the_op_it_decodes_the_call_as_in_its_header()
-> Result<(), Box<dyn Error>> {
    let node = connected(Script {
        at_once: vec![answered_with(&created())],
        after_release: Vec::new(),
    })
    .await?;
    let orders = OrdersClient::new(&node.client);

    within(
        "the attach of create",
        PATIENCE,
        orders.attach_create(call_id()?),
    )
    .await??;
    within(
        "the attach of move",
        PATIENCE,
        orders.attach_move(call_id()?),
    )
    .await??;

    assert_eq!(
        node.node
            .attaches
            .lock()
            .map_err(|_poisoned| "the attaches are poisoned")?
            .iter()
            .map(|header| header.expected_op.clone())
            .collect::<Vec<_>>(),
        [CREATE, "acme.orders.v1.Orders/Move"]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_typed_attach_to_a_call_of_another_op_is_the_refusal_of_the_node_and_decodes_nothing()
-> Result<(), Box<dyn Error>> {
    let node = connected(Script {
        at_once: vec![invoke_server_frame::Frame::Final(Final {
            outcome: Some(Outcome {
                code: OutcomeCode::IdempotencyConflict.into(),
                executed: Executed::No.into(),
                detail: "the call is of acme.orders.v1.Orders/Move, not of the expected acme.orders.v1.Orders/Create"
                    .to_owned(),
                detail_code: "ATTACH_OP_MISMATCH".to_owned(),
                call_id: CALL.to_owned(),
                ..Outcome::default()
            }),
            payload: Vec::new(),
            branches: Vec::new(),
        })],
        after_release: Vec::new(),
    })
    .await?;

    let attachment = within(
        "the attach",
        PATIENCE,
        OrdersClient::new(&node.client).attach_create(call_id()?),
    )
    .await??;

    let OrdersCreateAttachment::Ended(Err(CallError::Ostrel(failure))) = attachment else {
        return Err(format!("the refusal did not reach the caller: {attachment:?}").into());
    };
    assert_eq!(failure.code(), SdkOutcomeCode::IdempotencyConflict);
    assert_eq!(failure.executed(), SdkExecuted::No);
    assert_eq!(failure.detail_code(), "ATTACH_OP_MISMATCH");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_had_ended_is_attached_as_the_error_its_op_declares()
-> Result<(), Box<dyn Error>> {
    let node = connected(Script {
        at_once: vec![declared_insufficient_stock()],
        after_release: Vec::new(),
    })
    .await?;

    let attachment = within(
        "the attach",
        PATIENCE,
        OrdersClient::new(&node.client).attach_create(call_id()?),
    )
    .await??;

    let OrdersCreateAttachment::Ended(Err(CallError::App(declared))) = attachment else {
        return Err(format!("the call did not end declared: {attachment:?}").into());
    };
    assert!(matches!(
        declared.error(),
        OrdersCreateError::InsufficientStock(stock) if *stock == insufficient_stock()
    ));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_had_ended_is_attached_as_the_response_of_its_op() -> Result<(), Box<dyn Error>>
{
    let node = connected(Script {
        at_once: vec![answered_with(&created())],
        after_release: Vec::new(),
    })
    .await?;

    let attachment = within(
        "the attach",
        PATIENCE,
        OrdersClient::new(&node.client).attach_create(call_id()?),
    )
    .await??;

    let OrdersCreateAttachment::Ended(Ok(response)) = attachment else {
        return Err(format!("the call did not end with a response: {attachment:?}").into());
    };
    assert_eq!(response, created());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_attachment_of_an_op_without_declared_errors_ends_with_its_own_response_type()
-> Result<(), Box<dyn Error>> {
    let acknowledged = pb::Acknowledgement::default();
    let node = connected(Script {
        at_once: vec![ended_with(
            OutcomeCode::Ok,
            acknowledged.encode_to_vec(),
            None,
        )],
        after_release: Vec::new(),
    })
    .await?;

    let attachment = within(
        "the attach",
        PATIENCE,
        OrdersClient::new(&node.client).attach_move(call_id()?),
    )
    .await??;

    let OrdersMoveAttachment::Ended(Ok(response)) = attachment else {
        return Err(format!("the call did not end with a response: {attachment:?}").into());
    };
    assert_eq!(response, acknowledged);
    Ok(())
}

fn the_node_ends_it_before_accepting(code: OutcomeCode, executed: Executed) -> Script {
    Script {
        at_once: vec![invoke_server_frame::Frame::Final(Final {
            outcome: Some(Outcome {
                code: code.into(),
                executed: executed.into(),
                attempts: 1,
                ..Outcome::default()
            }),
            payload: Vec::new(),
            branches: Vec::new(),
        })],
        after_release: Vec::new(),
    }
}

async fn start_of_a_call_the_node_ended_before_accepting(
    code: OutcomeCode,
    executed: Executed,
) -> Result<Result<OrdersCreateHandle, CallError<OrdersCreateError>>, Box<dyn Error>> {
    let node = connected(the_node_ends_it_before_accepting(code, executed)).await?;
    Ok(within(
        "the start",
        PATIENCE,
        OrdersClient::new(&node.client)
            .create(create_request())
            .start(),
    )
    .await?)
}

async fn failure_of_a_start_the_node_ended_before_accepting(
    code: OutcomeCode,
    executed: Executed,
) -> Result<(SdkOutcomeCode, SdkExecuted), Box<dyn Error>> {
    match start_of_a_call_the_node_ended_before_accepting(code, executed).await? {
        Err(CallError::Ostrel(failure)) => {
            if let Some(interruption) = failure.interruption() {
                return Err(
                    format!("the failure carries an interruption: {interruption:?}").into(),
                );
            }
            Ok((failure.code(), failure.executed()))
        }
        other => {
            Err(format!("the start did not end with the outcome of the node: {other:?}").into())
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_the_node_rejects_before_accepting_ends_rejected_and_not_executed()
-> Result<(), Box<dyn Error>> {
    assert_eq!(
        failure_of_a_start_the_node_ended_before_accepting(OutcomeCode::Rejected, Executed::No)
            .await?,
        (SdkOutcomeCode::Rejected, SdkExecuted::No)
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_the_node_throttles_before_accepting_ends_throttled_and_not_executed()
-> Result<(), Box<dyn Error>> {
    assert_eq!(
        failure_of_a_start_the_node_ended_before_accepting(OutcomeCode::Throttled, Executed::No)
            .await?,
        (SdkOutcomeCode::Throttled, SdkExecuted::No)
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_whose_key_conflicts_ends_idempotency_conflict_and_not_executed()
-> Result<(), Box<dyn Error>> {
    assert_eq!(
        failure_of_a_start_the_node_ended_before_accepting(
            OutcomeCode::IdempotencyConflict,
            Executed::No
        )
        .await?,
        (SdkOutcomeCode::IdempotencyConflict, SdkExecuted::No)
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_whose_result_expired_ends_result_expired_and_not_executed()
-> Result<(), Box<dyn Error>> {
    assert_eq!(
        failure_of_a_start_the_node_ended_before_accepting(
            OutcomeCode::ResultExpired,
            Executed::No
        )
        .await?,
        (SdkOutcomeCode::ResultExpired, SdkExecuted::No)
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_the_node_cannot_serve_ends_unavailable_and_not_executed()
-> Result<(), Box<dyn Error>> {
    assert_eq!(
        failure_of_a_start_the_node_ended_before_accepting(OutcomeCode::Unavailable, Executed::No)
            .await?,
        (SdkOutcomeCode::Unavailable, SdkExecuted::No)
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_the_node_fails_internally_before_accepting_ends_internal_with_what_the_node_said()
-> Result<(), Box<dyn Error>> {
    assert_eq!(
        failure_of_a_start_the_node_ended_before_accepting(OutcomeCode::Internal, Executed::No)
            .await?,
        (SdkOutcomeCode::Internal, SdkExecuted::No)
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_the_node_ends_with_a_response_before_accepting_is_a_violation_of_the_protocol()
-> Result<(), Box<dyn Error>> {
    let ended =
        start_of_a_call_the_node_ended_before_accepting(OutcomeCode::Ok, Executed::Yes).await?;

    let Err(CallError::Ostrel(failure)) = ended else {
        return Err(format!("the start did not fail: {ended:?}").into());
    };
    assert_eq!(failure.code(), SdkOutcomeCode::Internal);
    assert_eq!(failure.executed(), SdkExecuted::Unknown);
    assert_eq!(
        failure.interruption(),
        Some(&Interruption::Protocol(
            ProtocolViolation::CompletedBeforeAccepted
        ))
    );
    Ok(())
}
