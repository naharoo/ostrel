use std::collections::BTreeSet;
use std::error::Error;
use std::future::{Future, IntoFuture};
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::time::Duration;

use ostrel::dev::settings::DevSettings;
use ostrel::node::StartupAbort;
use ostrel::node::serving::BindFailed;
use ostrel_backend::{Clock, ManualClock, SystemClock};
use ostrel_gateway_proto::ostrel::gateway::v1::GetCallRequest;
use ostrel_gateway_proto::ostrel::gateway::v1::gateway_client::GatewayClient;
use ostrel_sdk::{
    Attachment, Call, CallError, ClientId, Ctx, Executed, HandlerError, OutcomeCode,
    RegistrationError, RejectReason,
};
use prost::Message as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tonic::Code;
use tonic::transport::Channel;

use super::*;
use crate::call_log::CallLog;
use crate::drive::advancing;
use crate::stall::{Stalled, within};
use ostrel_contract_fixtures::example_contract::{
    CONTENT_HASH, DESCRIPTOR_SET, Orders, OrdersAmendError, OrdersCancelError, OrdersClient,
    OrdersCreateError, OrdersHandler, OrdersMoveError, OrdersReserveError, OrdersRestockError,
    OrdersTrackError, PACKAGE, pb,
};

type TestResult = Result<(), Box<dyn Error>>;

const DRIVEN_PATIENCE: Duration = Duration::from_secs(40);

/// A step that moves the clock at two fifths of real time: the 20 s of the clock's time a call is given
/// last 50 s of real time for its handler to start, and the heartbeats that renew a responder's 30 s lease,
/// every 10 s of real time, come well before the lease passes.
const SLOW_STEP: Duration = Duration::from_millis(100);

/// The time a call of the deadline test is given on the clock.
const CALL_TIME: Duration = Duration::from_secs(20);

/// The time the deadline test moves the clock past the deadline of its call, which is all that clock moves.
const PAST_THE_DEADLINE: Duration = Duration::from_secs(21);

/// A responder lease and an attempt lease longer than every move of the deadline test's clock together (the
/// drive's steps and the jump), so that the deadline is the only thing the clock crosses and no heartbeat,
/// which runs on real time, decides which of two reapers ends the call.
const LEASE_OUTLASTING_THE_CLOCK: &str = "3h";

/// The clock that moves while the drive waits for the handler never reaches the deadline of the call: the
/// drive gives up after `DRIVEN_PATIENCE`, having moved the clock one step every tick, which is less than the
/// time the call is given. So no slow machine can end the call before its handler starts.
const _: () = assert!(
    DRIVEN_PATIENCE.as_millis() / crate::drive::TICK.as_millis() * SLOW_STEP.as_millis()
        < CALL_TIME.as_millis()
);

/// A warehouse whose `move` starts and never finishes, so that only the node ends the call.
struct Stuck {
    started: CallLog<String>,
}

impl OrdersHandler for Stuck {
    fn create(
        &self,
        _ctx: Ctx,
        request: pb::CreateOrderRequest,
    ) -> impl Future<Output = Result<pb::CreateOrderResponse, HandlerError<OrdersCreateError>>> + Send
    {
        std::future::ready(Ok(pb::CreateOrderResponse {
            order_id: request.order_id,
        }))
    }

    fn cancel(
        &self,
        _ctx: Ctx,
        _request: pb::CancelOrderRequest,
    ) -> impl Future<Output = Result<pb::Acknowledgement, HandlerError<OrdersCancelError>>> + Send
    {
        std::future::ready(Ok(pb::Acknowledgement {}))
    }

    fn reserve(
        &self,
        _ctx: Ctx,
        _request: pb::ReserveRequest,
    ) -> impl Future<Output = Result<pb::Acknowledgement, HandlerError<OrdersReserveError>>> + Send
    {
        std::future::ready(Ok(pb::Acknowledgement {}))
    }

    fn track(
        &self,
        _ctx: Ctx,
        _request: pb::TrackRequest,
    ) -> impl Future<Output = Result<pb::Acknowledgement, HandlerError<OrdersTrackError>>> + Send
    {
        std::future::ready(Ok(pb::Acknowledgement {}))
    }

    fn r#move(
        &self,
        _ctx: Ctx,
        request: pb::CancelOrderRequest,
    ) -> impl Future<Output = Result<pb::Acknowledgement, HandlerError<OrdersMoveError>>> + Send
    {
        self.started.record(request.order_id);
        std::future::pending()
    }

    fn amend(
        &self,
        _ctx: Ctx,
        request: pb::CreateOrderRequest,
    ) -> impl Future<Output = Result<pb::CreateOrderResponse, HandlerError<OrdersAmendError>>> + Send
    {
        std::future::ready(Ok(pb::CreateOrderResponse {
            order_id: request.order_id,
        }))
    }

    fn restock(
        &self,
        _ctx: Ctx,
        request: pb::CreateOrderRequest,
    ) -> impl Future<Output = Result<pb::CreateOrderResponse, HandlerError<OrdersRestockError>>> + Send
    {
        std::future::ready(Ok(pb::CreateOrderResponse {
            order_id: request.order_id,
        }))
    }
}

fn every_port(node: &Node) -> Result<[SocketAddr; 3], Box<dyn Error>> {
    Ok([
        node.ports().listener(LISTENER).ok_or("no data listener")?,
        node.ports().control.ok_or("no control port")?,
        node.ports().ops,
    ])
}

/// What the caller that stays attached is answered when the clock passes the deadline of its call: the attached
/// stream reaches the deadline itself, so this scenario holds with the deadline reaper removed. The reaper is
/// pinned by `the_call_deadline_reaper_ends_a_call_at_its_deadline` of `ostrel-core`.
#[tokio::test(flavor = "multi_thread")]
async fn an_attached_caller_of_a_running_call_is_answered_deadline_exceeded_when_the_manual_clock_passes_its_deadline()
-> TestResult {
    let clock = Arc::new(ManualClock::new(SystemClock.now()));
    let mut settings = DevSettings::built_in().on_free_ports();
    settings.config.responders.lease_ttl = LEASE_OUTLASTING_THE_CLOCK.parse()?;
    let node = Node::start_on(settings, Arc::clone(&clock) as Arc<dyn Clock>).await?;
    node.push(PACKAGE, DESCRIPTOR_SET).await?;
    let client = node.client().await?;
    let started = CallLog::new();
    let handlers = Stuck {
        started: started.clone(),
    }
    .handlers()?;
    let responder = Responder::start(
        client
            .serve(handlers)
            .only(&[Orders::CANCEL, Orders::MOVE])
            .group("warehouse")
            .capacity(1)
            .drain_timeout(Duration::from_millis(100)),
    )
    .await?;
    let call = tokio::spawn(
        OrdersClient::new(&client)
            .r#move(pb::CancelOrderRequest {
                order_id: "o-1".to_owned(),
            })
            .timeout(CALL_TIME)
            .into_future(),
    );
    advancing(
        &clock,
        SLOW_STEP,
        "the handler starting",
        DRIVEN_PATIENCE,
        started.wait_for(1),
    )
    .await?;

    clock.advance(PAST_THE_DEADLINE)?;

    let ended = within("the call ending", PATIENCE, call).await??;
    let Err(CallError::Ostrel(failure)) = ended else {
        return Err(format!("expected the node to end the call, got {ended:?}").into());
    };
    assert_eq!(failure.code(), OutcomeCode::DeadlineExceeded);
    assert_eq!(failure.executed(), Executed::Unknown);
    assert_eq!(started.recorded(), ["o-1"]);
    assert_eq!(responder.stop().await, Ok(()));
    node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn two_nodes_started_at_once_serve_on_different_ports() -> TestResult {
    let (first, second) = tokio::join!(Node::start(), Node::start());
    let (first, second) = (first?, second?);

    for port in every_port(&first)? {
        assert!(
            !every_port(&second)?.contains(&port),
            "{port} is taken twice"
        );
    }
    first.client().await?;
    second.client().await?;
    first.shutdown().await?;
    second.shutdown().await?;
    Ok(())
}

const H2_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
const FRAME_HEADERS: u8 = 1;
const FRAME_SETTINGS: u8 = 4;
const FRAME_PING: u8 = 6;
const FRAME_GOAWAY: u8 = 7;
const FLAG_ACK: u8 = 1;
const FLAG_END_HEADERS: u8 = 4;

/// An HTTP/2 connection the test owns, opened to one port of a node. It never reconnects, and it honours what a
/// node's graceful shutdown asks of it (acknowledging settings and pings), so the node's wait for its
/// connections ends and no other process can answer in its place.
struct HeldConnection(tokio::net::TcpStream);

fn frame(kind: u8, flags: u8, payload: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
    let length = u32::try_from(payload.len())?.to_be_bytes();
    let mut bytes = vec![length[1], length[2], length[3], kind, flags, 0, 0, 0, 0];
    bytes.extend_from_slice(payload);
    Ok(bytes)
}

impl HeldConnection {
    /// Opens the connection and returns once the node has sent its settings, which shows that the node accepted
    /// it and serves it as HTTP/2.
    async fn open(address: SocketAddr) -> Result<Self, Box<dyn Error>> {
        let mut stream = within(
            "the connection opening",
            PATIENCE,
            tokio::net::TcpStream::connect(address),
        )
        .await??;
        stream.write_all(H2_PREFACE).await?;
        stream.write_all(&frame(FRAME_SETTINGS, 0, &[])?).await?;
        let mut held = Self(stream);
        loop {
            let (kind, flags, _payload) =
                within("the node's settings", PATIENCE, held.read_frame()).await??;
            if kind == FRAME_SETTINGS && flags & FLAG_ACK == 0 {
                held.0
                    .write_all(&frame(FRAME_SETTINGS, FLAG_ACK, &[])?)
                    .await?;
                return Ok(held);
            }
        }
    }

    /// Opens a request that it never finishes, and returns once the node has read it: a ping sent after the
    /// request is answered.
    async fn with_an_unfinished_request(mut self) -> Result<Self, Box<dyn Error>> {
        let token = *b"heldping";
        let headers = [&[0x83_u8, 0x86, 0x84, 0x01, 0x04][..], b"node"].concat();
        let mut request = frame(FRAME_HEADERS, FLAG_END_HEADERS, &headers)?;
        request[8] = 1;
        self.0.write_all(&request).await?;
        self.0.write_all(&frame(FRAME_PING, 0, &token)?).await?;
        loop {
            let (kind, flags, payload) =
                within("the answer to the ping", PATIENCE, self.read_frame()).await??;
            if kind == FRAME_PING && flags & FLAG_ACK != 0 && payload == token {
                return Ok(self);
            }
        }
    }

    async fn read_frame(&mut self) -> Result<(u8, u8, Vec<u8>), std::io::Error> {
        let mut header = [0_u8; 9];
        self.0.read_exact(&mut header).await?;
        let length = u32::from_be_bytes([0, header[0], header[1], header[2]]);
        let mut payload = vec![0_u8; usize::try_from(length).unwrap_or(usize::MAX)];
        self.0.read_exact(&mut payload).await?;
        Ok((header[3], header[4], payload))
    }

    /// Reads what the node sends and answers none of it, until the node ends the connection.
    async fn until_cut(mut self) -> Result<(), std::io::Error> {
        loop {
            match self.read_frame().await {
                Ok(_ignored) => {}
                Err(ended)
                    if matches!(
                        ended.kind(),
                        std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
                    ) =>
                {
                    return Ok(());
                }
                Err(failed) => return Err(failed),
            }
        }
    }

    /// Answers the node until it closes the connection, and says whether the node announced that it was going
    /// away (`GOAWAY`) before it closed.
    async fn until_closed(mut self) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let mut told_it_was_going = false;
        loop {
            match self.read_frame().await {
                Ok((FRAME_GOAWAY, _flags, _payload)) => told_it_was_going = true,
                Ok((FRAME_PING, flags, payload)) if flags & FLAG_ACK == 0 => {
                    self.0
                        .write_all(
                            &frame(FRAME_PING, FLAG_ACK, &payload).map_err(|e| e.to_string())?,
                        )
                        .await?;
                }
                Ok((FRAME_SETTINGS, flags, _payload)) if flags & FLAG_ACK == 0 => {
                    self.0
                        .write_all(
                            &frame(FRAME_SETTINGS, FLAG_ACK, &[]).map_err(|e| e.to_string())?,
                        )
                        .await?;
                }
                Ok(_other) => {}
                Err(ended) if ended.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(told_it_was_going);
                }
                Err(failed) => return Err(failed.into()),
            }
        }
    }
}

/// One held connection to each port of `node`, each answering the node until it closes it.
async fn connections_held_to_every_port(
    node: &Node,
) -> Result<Vec<tokio::task::JoinHandle<Result<bool, Box<dyn Error + Send + Sync>>>>, Box<dyn Error>>
{
    let mut ending = Vec::new();
    for port in every_port(node)? {
        ending.push(tokio::spawn(
            HeldConnection::open(port).await?.until_closed(),
        ));
    }
    Ok(ending)
}

/// Every connection of `ending` was told the node was going away and then closed: the node ended what it held
/// on all three of its ports, with no connection of the test's to a port that another process could answer on.
async fn assert_every_connection_closed_after_goaway(
    ending: Vec<tokio::task::JoinHandle<Result<bool, Box<dyn Error + Send + Sync>>>>,
) -> TestResult {
    for closing in ending {
        let told_it_was_going = within("a held connection closing", PATIENCE, closing)
            .await?
            .map_err(|joined| joined.to_string())?
            .map_err(|failed| failed.to_string())?;
        assert!(told_it_was_going, "the node closed without a GOAWAY");
    }
    Ok(())
}

/// A node owns its listeners and the connections it accepted, on a thread that `shutdown` joins, so what one
/// process can prove of "letting its ports go" is that a connection held on each port before the shutdown is
/// ended and that the serving future, which owns its listeners and so drops them, returned. A client that
/// reconnected could be answered by another process that took the port, so each connection is held and none
/// reconnects, and no test binds a port.
#[tokio::test(flavor = "multi_thread")]
async fn a_node_that_was_shut_down_ends_the_connection_held_on_each_of_its_ports_and_returns()
-> TestResult {
    let node = Node::start().await?;
    let ending = connections_held_to_every_port(&node).await?;

    node.shutdown().await?;

    assert_every_connection_closed_after_goaway(ending).await
}

/// A client that completed the handshake on the ops port, holds a request it never finishes and ignores the
/// node's `GOAWAY` keeps the port's connection busy for ever; the node's shutdown cuts it at its shutdown grace
/// instead of waiting for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_node_with_a_request_on_its_ops_port_that_never_ends_still_shuts_down() -> TestResult {
    let mut settings = DevSettings::built_in().on_free_ports();
    settings.config.node.shutdown_grace = "200ms".parse()?;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let node = Node::start_on(settings, clock).await?;
    let stuck = HeldConnection::open(node.ports().ops)
        .await?
        .with_an_unfinished_request()
        .await?;

    node.shutdown().await?;

    within("the connection ending", PATIENCE, stuck.until_cut()).await??;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_dropped_without_a_shutdown_ends_the_connection_held_on_each_of_its_ports()
-> TestResult {
    let node = Node::start().await?;
    let ending = connections_held_to_every_port(&node).await?;

    drop(node);

    assert_every_connection_closed_after_goaway(ending).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_of_any_client_id_is_admitted_and_so_is_a_caller_with_no_token() -> TestResult {
    let node = Node::start().await?;
    node.client_as("never-registered".parse::<ClientId>()?)
        .await?;

    let address = node.ports().listener(LISTENER).ok_or("no data listener")?;
    let channel = Channel::from_shared(format!("http://{address}"))?
        .connect()
        .await?;
    let tokenless = GatewayClient::new(channel)
        .get_call(GetCallRequest {
            call_id: "c_01890000-0000-7000-8000-000000000000".to_owned(),
            include_result: false,
            on_behalf_of: String::new(),
        })
        .await
        .err()
        .map(|status| status.code());

    assert_eq!(
        tokenless,
        Some(Code::NotFound),
        "a caller without a token reaches the call lookup as the client dev"
    );
    node.shutdown().await?;
    Ok(())
}

/// A user token nobody signed, which names the user `ann`.
const UNSIGNED_USER_TOKEN: &str =
    "eyJhbGciOiJub25lIn0.eyJpc3MiOiJodHRwczovL2lkcC5hY21lLmNvbSIsInN1YiI6ImFubiJ9.";

#[tokio::test(flavor = "multi_thread")]
async fn a_dev_node_accepts_a_call_made_on_behalf_of_the_user_of_a_token_nobody_signed()
-> TestResult {
    let node = Node::start().await?;
    node.push(PACKAGE, DESCRIPTOR_SET).await?;
    let client = node.client().await?;
    let call = Call::of(
        Orders::CANCEL.parse()?,
        pb::CancelOrderRequest {
            order_id: "o-1".to_owned(),
        }
        .encode_to_vec(),
    )
    .on_behalf_of(UNSIGNED_USER_TOKEN.parse()?);

    let started = within("the call being accepted", PATIENCE, client.start(call)).await?;

    let attachment = started.map_err(|failure| failure.to_string())?;
    assert!(
        matches!(attachment, Attachment::Running(_)),
        "the node did not accept the call: {attachment:?}"
    );
    node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_whose_config_names_no_dev_listener_has_no_endpoint_and_is_not_left_running()
-> TestResult {
    let mut settings = DevSettings::built_in().on_free_ports();
    settings.config.listeners[0].name = "internal".to_owned();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);

    let started = Node::start_on(settings, clock).await;

    let Err(error) = started else {
        return Err("a node without the listener the testkit calls through started".into());
    };
    assert_eq!(
        error.to_string(),
        "the node has no listener named `dev` to call through"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_that_cannot_bind_its_ops_port_aborts_with_the_bind_failure() -> TestResult {
    let taken = TcpListener::bind("127.0.0.1:0")?;
    let busy = taken.local_addr()?;
    let mut settings = DevSettings::built_in().on_free_ports();
    settings.config.ops.bind = busy.to_string().parse()?;
    let clock: Arc<dyn Clock> = Arc::new(ManualClock::new(SystemClock.now()));

    let started = Node::start_on(settings, clock).await;

    let Err(StartError::Aborted(StartupAbort::Bind(BindFailed { address, source }))) = started
    else {
        return Err(format!("expected a bind failure, got {:?}", started.err()).into());
    };
    assert_eq!(address, busy.to_string());
    assert_eq!(source.kind(), std::io::ErrorKind::AddrInUse);
    Ok(())
}

#[test]
fn the_op_of_the_example_contract_the_tests_call_is_the_one_the_stub_names() {
    assert_eq!(Orders::CREATE, "acme.orders.v1.Orders/Create");
    assert_eq!(PACKAGE, "acme.orders.v1");
}

#[tokio::test(flavor = "multi_thread")]
async fn pushing_the_example_contract_answers_its_first_revision() -> TestResult {
    let node = Node::start().await?;

    let pushed = node.push(PACKAGE, DESCRIPTOR_SET).await?;

    assert_eq!(
        (
            pushed.revision,
            pushed.content_hash.as_str(),
            pushed.diff_summary.as_str()
        ),
        (Some(1), CONTENT_HASH, "first revision")
    );
    assert_eq!(pushed.warnings, Vec::<String>::new());
    node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn pushing_bytes_that_are_no_descriptor_set_is_refused_with_what_the_node_found() -> TestResult
{
    let node = Node::start().await?;

    let refused = node.push(PACKAGE, b"not a descriptor set").await;

    assert_eq!(
        refused.map_err(|error| error.to_string()),
        Err("acme.orders.v1: DESCRIPTOR_SET_INVALID: the descriptor set is not valid: descriptor set does not decode as a google.protobuf.FileDescriptorSet".to_owned())
    );
    node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_of_a_contract_the_node_serves_no_revision_of_is_refused_and_ends() -> TestResult
{
    let node = Node::start().await?;
    let client = node.client().await?;
    let handlers = Stuck {
        started: CallLog::new(),
    }
    .handlers()?;

    let ended = Responder::spawn(client.serve(handlers).group("warehouse").capacity(1))
        .ended()
        .await;

    assert_eq!(
        ended,
        Err(StopError::Serve(ServeError::RegistrationRefused {
            reason: RejectReason::NotFound,
            violations: vec!["this node serves no revision of acme.orders.v1".to_owned()],
        }))
    );
    node.shutdown().await?;
    Ok(())
}

/// The op the call goes to waits for no responder, so a call made before the registration is refused
/// `NO_RESPONDERS`: only the ready signal makes the first call served.
#[tokio::test(flavor = "multi_thread")]
#[expect(
    deprecated,
    reason = "Cancel is the only op of the example contract that the stuck handler answers"
)]
async fn a_responder_that_is_ready_is_served_by_the_first_call_it_gets() -> TestResult {
    let node = Node::start().await?;
    node.push(PACKAGE, DESCRIPTOR_SET).await?;
    let client = node.client().await?;
    let handlers = Stuck {
        started: CallLog::new(),
    }
    .handlers()?;
    let responder = Responder::start(
        client
            .serve(handlers)
            .only(&[Orders::CANCEL, Orders::MOVE])
            .group("warehouse")
            .capacity(1),
    )
    .await?;

    let answered = OrdersClient::new(&client)
        .cancel(pb::CancelOrderRequest {
            order_id: "first".to_owned(),
        })
        .into_future()
        .await;
    assert_eq!(
        answered.map_err(|error| error.to_string()),
        Ok(pb::Acknowledgement {})
    );
    responder.stop().await?;
    node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn starting_a_responder_the_node_refuses_fails_with_the_refusal() -> TestResult {
    let node = Node::start().await?;
    let client = node.client().await?;
    let handlers = Stuck {
        started: CallLog::new(),
    }
    .handlers()?;

    let started = Responder::start(client.serve(handlers).group("warehouse").capacity(1)).await;

    assert_eq!(
        started.map(|_responder| ()),
        Err(StopError::Serve(ServeError::RegistrationRefused {
            reason: RejectReason::NotFound,
            violations: vec!["this node serves no revision of acme.orders.v1".to_owned()],
        }))
    );
    node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_the_node_refuses_is_never_ready_and_fails_with_the_refusal() -> TestResult {
    let node = Node::start().await?;
    let client = node.client().await?;
    let handlers = Stuck {
        started: CallLog::new(),
    }
    .handlers()?;
    let mut responder = Responder::spawn(client.serve(handlers).group("warehouse").capacity(1));

    let ready = responder.until_ready().await;

    assert_eq!(
        ready,
        Err(StopError::Serve(ServeError::RegistrationRefused {
            reason: RejectReason::NotFound,
            violations: vec!["this node serves no revision of acme.orders.v1".to_owned()],
        }))
    );
    node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_the_node_refuses_is_asked_again_and_answers_the_refusal_again() -> TestResult {
    let node = Node::start().await?;
    let client = node.client().await?;
    let handlers = Stuck {
        started: CallLog::new(),
    }
    .handlers()?;
    let mut responder = Responder::spawn(client.serve(handlers).group("warehouse").capacity(1));

    let first = responder.until_ready().await;
    let again = responder.until_ready().await;

    let refusal = Err(StopError::Serve(ServeError::RegistrationRefused {
        reason: RejectReason::NotFound,
        violations: vec!["this node serves no revision of acme.orders.v1".to_owned()],
    }));
    assert_eq!(first, refusal);
    assert_eq!(again, refusal);
    node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ready_responder_is_asked_again_and_answers_ready_again() -> TestResult {
    let node = Node::start().await?;
    node.push(PACKAGE, DESCRIPTOR_SET).await?;
    let client = node.client().await?;
    let handlers = Stuck {
        started: CallLog::new(),
    }
    .handlers()?;
    let mut responder = Responder::spawn(
        client
            .serve(handlers)
            .only(&[Orders::CANCEL, Orders::MOVE])
            .group("warehouse")
            .capacity(1),
    );

    assert_eq!(responder.until_ready().await, Ok(()));
    assert_eq!(responder.until_ready().await, Ok(()));
    responder.stop().await?;
    node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_on_a_manual_clock_gives_the_test_the_clock_it_reads_and_serves_clients()
-> TestResult {
    let before = SystemClock.now();
    let (node, clock) = Node::start_with_manual_clock().await?;

    let start = clock.now();
    let advanced = clock.advance(Duration::from_secs(90))?;

    assert!(start >= before, "the clock starts at the system time");
    assert_eq!(advanced.unix_micros() - start.unix_micros(), 90_000_000);
    node.client().await?;
    node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_a_responder_that_could_not_register_answers_why_it_ended() -> TestResult {
    let node = Node::start().await?;
    let client = node.client().await?;
    let handlers = Stuck {
        started: CallLog::new(),
    }
    .handlers()?;

    let stopped = Responder::spawn(client.serve(handlers).capacity(1))
        .stop()
        .await;

    assert_eq!(
        stopped,
        Err(StopError::Serve(ServeError::Registration(
            RegistrationError::InRegistration {
                position: 1,
                group: None,
                source: Box::new(RegistrationError::GroupMissing),
            }
        )))
    );
    node.shutdown().await?;
    Ok(())
}

async fn node_labels_of_scrape(node: &Node) -> Result<BTreeSet<String>, Box<dyn Error>> {
    let scraped = reqwest::get(format!("http://{}/metrics", node.ports().ops)).await?;
    assert_eq!(scraped.status().as_u16(), 200);
    let text = scraped.text().await?;
    assert!(text.contains("ostrel_build_info"), "{text}");
    Ok(text
        .split("node=\"")
        .skip(1)
        .filter_map(|rest| rest.split_once('"'))
        .map(|(id, _)| id.to_owned())
        .collect())
}

#[tokio::test(flavor = "multi_thread")]
async fn two_nodes_in_one_process_each_serve_their_own_metrics() -> TestResult {
    let (first, second) = tokio::join!(Node::start(), Node::start());
    let (first, second) = (first?, second?);

    let first_ids = node_labels_of_scrape(&first).await?;
    let second_ids = node_labels_of_scrape(&second).await?;

    assert_eq!(
        (first_ids.len(), second_ids.len()),
        (1, 1),
        "each scrape carries exactly one node: {first_ids:?} and {second_ids:?}"
    );
    assert_ne!(first_ids, second_ids);
    first.shutdown().await?;
    second.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_nobody_serves_ends_no_responders_at_once_and_not_after_the_dispatch_grace()
-> TestResult {
    let (node, _clock) = Node::start_with_manual_clock().await?;
    node.push(PACKAGE, DESCRIPTOR_SET).await?;
    let client = node.client().await?;

    let ended = within(
        "the call ending",
        PATIENCE,
        OrdersClient::new(&client)
            .r#move(pb::CancelOrderRequest {
                order_id: "o-1".to_owned(),
            })
            .into_future(),
    )
    .await?;

    let Err(CallError::Ostrel(failure)) = ended else {
        return Err(format!("expected the node to end the call, got {ended:?}").into());
    };
    assert_eq!(failure.code(), OutcomeCode::NoResponders);
    assert_eq!(failure.executed(), Executed::No);
    node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
#[expect(
    deprecated,
    reason = "Cancel is the only op of the example contract that the stuck handler answers"
)]
async fn a_responder_that_registers_right_after_a_push_is_served() -> TestResult {
    let node = Node::start().await?;
    node.push(PACKAGE, DESCRIPTOR_SET).await?;
    let client = node.client().await?;
    let handlers = Stuck {
        started: CallLog::new(),
    }
    .handlers()?;
    let responder = Responder::start(
        client
            .serve(handlers)
            .only(&[Orders::CANCEL, Orders::MOVE])
            .group("warehouse")
            .capacity(1),
    )
    .await?;

    let answered = OrdersClient::new(&client)
        .cancel(pb::CancelOrderRequest {
            order_id: "first".to_owned(),
        })
        .into_future()
        .await;

    assert!(answered.is_ok(), "{answered:?}");
    responder.stop().await?;
    node.shutdown().await?;
    Ok(())
}

#[test]
fn a_thread_that_ends_is_joined_with_its_answer() {
    let thread = std::thread::spawn(|| 7);

    let joined = joined_within("the thread ending", Duration::from_secs(60), thread);

    assert_eq!(joined.ok().and_then(Result::ok), Some(7));
}

#[test]
fn a_thread_that_panicked_is_joined_with_the_panic() {
    let thread = std::thread::spawn(|| -> u8 { panic!("the thread panics") });

    let joined = joined_within("the thread ending", Duration::from_secs(60), thread);

    assert!(matches!(joined, Ok(Err(_))));
}

#[test]
fn a_thread_that_does_not_end_stalls_naming_what_it_was_joined_for() {
    let (release, held) = std::sync::mpsc::channel::<()>();
    let thread = std::thread::spawn(move || held.recv().is_err());

    let joined = joined_within("the thread ending", Duration::from_millis(50), thread);

    assert_eq!(
        joined.err(),
        Some(Stalled {
            what: "the thread ending".to_owned(),
            after: Duration::from_millis(50),
        })
    );
    drop(release);
}

const HTTP_LISTENER: &str = "dev-http";

/// The longest a request waits for its call, which the drive of the 202 test passes by moving the clock.
const SHORT_SYNC_WAIT: &str = "1s";

async fn client_token(address: SocketAddr) -> Result<String, Box<dyn Error>> {
    let issued = reqwest::Client::new()
        .post(format!("http://{address}/oauth2/token"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body("grant_type=client_credentials&client_id=testkit&client_secret=unused")
        .send()
        .await?;
    assert_eq!(issued.status().as_u16(), 200);
    issued.json::<serde_json::Value>().await?["access_token"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "the token endpoint issued no access token".into())
}

/// The `Location` of a `202` is a path of the listener that answered it, and the call it names is read there.
#[tokio::test(flavor = "multi_thread")]
async fn the_location_of_an_accepted_call_resolves_on_the_listener_that_issued_it() -> TestResult {
    let clock = Arc::new(ManualClock::new(SystemClock.now()));
    let mut settings = DevSettings::built_in().on_free_ports();
    settings.config.responders.lease_ttl = LEASE_OUTLASTING_THE_CLOCK.parse()?;
    let http = settings
        .config
        .listeners
        .iter_mut()
        .find(|listener| listener.name == HTTP_LISTENER)
        .ok_or("the dev config has no http listener")?;
    http.http = Some(ostrel_config::HttpListenerConfig {
        max_sync_wait: SHORT_SYNC_WAIT.parse()?,
        ..ostrel_config::HttpListenerConfig::default()
    });
    let node = Node::start_on(settings, Arc::clone(&clock) as Arc<dyn Clock>).await?;
    node.push(PACKAGE, DESCRIPTOR_SET).await?;
    let client = node.client().await?;
    let started = CallLog::new();
    let handlers = Stuck {
        started: started.clone(),
    }
    .handlers()?;
    let responder = Responder::start(
        client
            .serve(handlers)
            .only(&[Orders::CANCEL, Orders::MOVE])
            .group("warehouse")
            .capacity(1)
            .drain_timeout(Duration::from_millis(100)),
    )
    .await?;
    let address = node
        .ports()
        .listener(HTTP_LISTENER)
        .ok_or("the node serves no http listener")?;
    let token = client_token(address).await?;

    let accepted = advancing(
        &clock,
        SLOW_STEP,
        "the accepted call being answered",
        DRIVEN_PATIENCE,
        reqwest::Client::new()
            .post(format!("http://{address}/v1/ops/{}", Orders::MOVE))
            .bearer_auth(&token)
            .header("content-type", "application/json")
            .body(r#"{"orderId":"o-1"}"#)
            .send(),
    )
    .await??;

    assert_eq!(accepted.status().as_u16(), 202);
    let location = accepted
        .headers()
        .get("location")
        .and_then(|value| value.to_str().ok())
        .ok_or("the 202 names no Location")?
        .to_owned();
    let call_id = accepted
        .headers()
        .get("ostrel-call-id")
        .and_then(|value| value.to_str().ok())
        .ok_or("the 202 names no call")?
        .to_owned();
    assert_eq!(location, format!("/v1/calls/{call_id}"));
    let read = reqwest::Client::new()
        .get(format!("http://{address}{location}"))
        .bearer_auth(&token)
        .send()
        .await?;
    assert_eq!(read.status().as_u16(), 200);
    assert_eq!(
        read.headers()
            .get("ostrel-call-id")
            .and_then(|value| value.to_str().ok()),
        Some(call_id.as_str())
    );
    let handled = advancing(
        &clock,
        SLOW_STEP,
        "the handler starting",
        DRIVEN_PATIENCE,
        started.wait_for(1),
    )
    .await?;
    assert_eq!(handled, ["o-1"]);
    responder.stop().await?;
    node.shutdown().await?;
    Ok(())
}
