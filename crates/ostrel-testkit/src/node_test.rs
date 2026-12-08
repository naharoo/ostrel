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
use ostrel_proto::ostrel::gateway::v1::gateway_client::GatewayClient;
use ostrel_proto::ostrel::gateway::v1::{GetCallRequest, RejectReason};
use ostrel_sdk::{
    CallError, CallTimeout, ClientId, Ctx, Executed, HandlerError, OutcomeCode, RegistrationError,
    RpcFailed, StatusRead,
};
use tonic::Code;
use tonic::transport::Channel;

use super::*;
use crate::call_log::CallLog;
use crate::drive::advancing;
use crate::example_contract::{
    CONTENT_HASH, DESCRIPTOR_SET, Orders, OrdersAmendError, OrdersCancelError, OrdersClient,
    OrdersCreateError, OrdersHandler, OrdersMoveError, OrdersReserveError, OrdersRestockError,
    OrdersTrackError, PACKAGE, pb,
};
use crate::stall::{Stalled, within};

type TestResult = Result<(), Box<dyn Error>>;

/// Asks the op the responder serves besides the one under test until it is answered, since a node dispatches a
/// call at once and refuses it when no responder has registered yet.
#[expect(
    deprecated,
    reason = "Cancel is the only op of the example contract that takes no idempotency key and is not the one under test"
)]
async fn until_served(client: &Client) -> TestResult {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let probe = OrdersClient::new(client)
            .cancel(pb::CancelOrderRequest {
                order_id: "probe".to_owned(),
            })
            .into_future()
            .await;
        match probe {
            Ok(_) => return Ok(()),
            Err(CallError::Ostrel(failure)) if failure.code() == OutcomeCode::NoResponders => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(format!(
                        "no responder was served within {PATIENCE:?}, the last answer was {failure:?}"
                    )
                    .into());
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(other) => return Err(other.into()),
        }
    }
}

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
    let mut responder = Responder::start(
        client
            .serve(handlers)
            .only(&[Orders::CANCEL, Orders::MOVE])
            .group("warehouse")
            .capacity(1)
            .drain_timeout(Duration::from_millis(100)),
    );
    responder.until_ready().await?;
    let call = tokio::spawn(
        OrdersClient::new(&client)
            .r#move(pb::CancelOrderRequest {
                order_id: "o-1".to_owned(),
            })
            .timeout(CallTimeout::try_from(CALL_TIME)?)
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

/// A call that no node knows, which a node that serves the client's connection answers `NOT_FOUND` and one
/// that does not leaves unanswered by `UNAVAILABLE`.
async fn status_of_an_unknown_call(client: &Client) -> Result<(), RpcFailed> {
    let unknown = "c_01890000-0000-7000-8000-000000000000"
        .parse()
        .expect("the test's own call id");
    client
        .call_status(unknown, StatusRead::StateOnly)
        .await
        .map(|_found| ())
}

fn refused_with(code: Code) -> impl Fn(&RpcFailed) -> bool {
    move |failed| matches!(failed, RpcFailed::Refused { code: refused, .. } if *refused == code)
}

/// A node owns its listeners and the connections it accepted, on a thread that `shutdown` joins, so what one
/// process can prove of "letting its ports go" is that the connection a client held before the shutdown is
/// ended and that the serving future returned. Another process can enter the port namespace between a shutdown
/// and any bind of the same port, so no test binds one.
#[tokio::test(flavor = "multi_thread")]
async fn a_node_that_was_shut_down_ends_the_connection_a_client_held_and_another_node_starts()
-> TestResult {
    let node = Node::start().await?;
    let client = node.client().await?;
    let before = status_of_an_unknown_call(&client).await;
    assert!(
        before.as_ref().is_err_and(refused_with(Code::NotFound)),
        "the node answers over the connection the client holds, got {before:?}"
    );

    node.shutdown().await?;

    let after = status_of_an_unknown_call(&client).await;
    assert!(
        after.as_ref().is_err_and(refused_with(Code::Unavailable)),
        "the connection the client held ended with the node, got {after:?}"
    );
    Node::start().await?.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_dropped_without_a_shutdown_ends_the_connection_a_client_held() -> TestResult {
    let node = Node::start().await?;
    let client = node.client().await?;
    let before = status_of_an_unknown_call(&client).await;
    assert!(
        before.as_ref().is_err_and(refused_with(Code::NotFound)),
        "the node answers over the connection the client holds, got {before:?}"
    );

    drop(node);

    let after = status_of_an_unknown_call(&client).await;
    assert!(
        after.as_ref().is_err_and(refused_with(Code::Unavailable)),
        "the connection the client held ended with the node, got {after:?}"
    );
    Ok(())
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
        pushed,
        format!("revision 1 ({CONTENT_HASH}): first revision")
    );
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

    let ended = Responder::start(client.serve(handlers).group("warehouse").capacity(1))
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
    let mut responder = Responder::start(
        client
            .serve(handlers)
            .only(&[Orders::CANCEL, Orders::MOVE])
            .group("warehouse")
            .capacity(1),
    );

    responder.until_ready().await?;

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
async fn a_responder_the_node_refuses_is_never_ready_and_fails_with_the_refusal() -> TestResult {
    let node = Node::start().await?;
    let client = node.client().await?;
    let handlers = Stuck {
        started: CallLog::new(),
    }
    .handlers()?;
    let mut responder = Responder::start(client.serve(handlers).group("warehouse").capacity(1));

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
    let mut responder = Responder::start(client.serve(handlers).group("warehouse").capacity(1));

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
    let mut responder = Responder::start(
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

    let stopped = Responder::start(client.serve(handlers).capacity(1))
        .stop()
        .await;

    assert_eq!(
        stopped,
        Err(StopError::Serve(ServeError::Registration(
            RegistrationError::GroupMissing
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
    );

    within("the responder serving", PATIENCE, until_served(&client)).await??;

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
