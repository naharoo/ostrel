//! The responder fixture of the Rust SDK in the cross-language matrix: the five ops of the example contract,
//! answered as the matrix scripts them, each answer carrying this SDK's name.
//!
//! `--endpoint <url> --client-id <id> --secret <secret> --group <name>`. It prints `ready` once the node
//! holds every registration, or `not ready: <reason>`, and nothing else; it drains and exits on `SIGTERM`.

use std::future::{Future, ready};
use std::process::ExitCode;
use std::time::Duration;

use ostrel_contract_fixtures::example_contract::{
    Feed, FeedChatError, FeedHandler, FeedSyncError, FeedWatchError, Notices, NoticesAnnounceError,
    NoticesConfirmError, NoticesHandler, Orders, OrdersAmendError, OrdersCancelError,
    OrdersCreateError, OrdersHandler, OrdersMoveError, OrdersReserveError, OrdersRestockError,
    OrdersTrackError, pb,
};
use ostrel_e2e::polyglot::fixture_args::ResponderFixtureArgs;
use ostrel_e2e::polyglot::refusal::said_of;
use ostrel_e2e::responder_process::{NOT_READY_PREFIX, READY_LINE};
use ostrel_sdk::{Client, Config, Credentials, Ctx, Endpoint, HandlerError, Incoming, Sender};
use tokio::signal::unix::{SignalKind, signal};

/// How many attempts of the matrix a registration takes at once: every exchange of a cell is called on its
/// own, so one would do; four leaves room for the attempts of a cell that is retried.
const CAPACITY: u32 = 4;

/// How long the responder drains for when it is told to stop.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(3);

fn main() -> ExitCode {
    let args = match ResponderFixtureArgs::parse(std::env::args().skip(1)) {
        Ok(parsed) => parsed,
        Err(unusable) => return refused(&unusable),
    };
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(unbuildable) => return refused(&unbuildable),
    };
    match runtime.block_on(run(args)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => refused(&*failure),
    }
}

async fn run(args: ResponderFixtureArgs) -> Result<(), Box<dyn std::error::Error>> {
    let endpoint: Endpoint = args.endpoint.parse()?;
    let client = Client::connect(&Config::new(
        endpoint,
        Credentials::ClientSecret {
            client_id: args.client_id.parse()?,
            secret: args.secret.try_into()?,
        },
    ))
    .await?;
    let mut terminated = signal(SignalKind::terminate())?;
    // One Session holds one registration of a contract in a group, so the five ops of the three services
    // of `acme.orders.v1` are served by one registration.
    let handlers = OrdersHandler::handlers(Matrix)?
        .and(NoticesHandler::handlers(Matrix)?)?
        .and(FeedHandler::handlers(Matrix)?)?;
    let mut serving = client
        .serve(handlers)
        .only(&[
            Orders::CREATE,
            Notices::ANNOUNCE,
            Feed::WATCH,
            Feed::SYNC,
            Feed::CHAT,
        ])
        .group(&args.group)
        .capacity(CAPACITY)
        .drain_timeout(DRAIN_TIMEOUT);
    let ready = serving.ready();
    let announcing = tokio::spawn(async move {
        match ready.wait().await {
            Ok(()) => say(READY_LINE),
            Err(not_ready) => say(&format!("{NOT_READY_PREFIX}{}", said_of(&not_ready))),
        }
    });
    let served = serving
        .run_until(async move {
            terminated.recv().await;
        })
        .await;
    announcing.await?;
    served?;
    Ok(())
}

/// The responder of the matrix: every answer carries the name of the SDK that wrote it.
#[derive(Clone, Copy)]
struct Matrix;

/// An op the matrix does not script, which no registration of this fixture serves.
#[derive(Debug, thiserror::Error)]
#[error(
    "the matrix fixture serves only Orders/Create, Feed/Watch, Feed/Sync, Feed/Chat and Notices/Announce"
)]
struct NotOfTheMatrix;

fn unserved<E>() -> HandlerError<E> {
    HandlerError::undeclared(NotOfTheMatrix)
}

fn event(status: &str) -> pb::OrderEvent {
    pb::OrderEvent {
        order_id: ostrel_sdk::SDK_NAME.to_owned(),
        status: status.to_owned(),
    }
}

impl OrdersHandler for Matrix {
    fn create(
        &self,
        _ctx: Ctx,
        request: pb::CreateOrderRequest,
    ) -> impl Future<Output = Result<pb::CreateOrderResponse, HandlerError<OrdersCreateError>>> + Send
    {
        ready(Ok(pb::CreateOrderResponse {
            order_id: format!("{}@{}", request.order_id, ostrel_sdk::SDK_NAME),
        }))
    }

    fn amend(
        &self,
        _ctx: Ctx,
        _request: pb::CreateOrderRequest,
    ) -> impl Future<Output = Result<pb::CreateOrderResponse, HandlerError<OrdersAmendError>>> + Send
    {
        ready(Err(unserved()))
    }

    fn restock(
        &self,
        _ctx: Ctx,
        _request: pb::CreateOrderRequest,
    ) -> impl Future<Output = Result<pb::CreateOrderResponse, HandlerError<OrdersRestockError>>> + Send
    {
        ready(Err(unserved()))
    }

    fn cancel(
        &self,
        _ctx: Ctx,
        _request: pb::CancelOrderRequest,
    ) -> impl Future<Output = Result<pb::Acknowledgement, HandlerError<OrdersCancelError>>> + Send
    {
        ready(Err(unserved()))
    }

    fn reserve(
        &self,
        _ctx: Ctx,
        _request: pb::ReserveRequest,
    ) -> impl Future<Output = Result<pb::Acknowledgement, HandlerError<OrdersReserveError>>> + Send
    {
        ready(Err(unserved()))
    }

    fn track(
        &self,
        _ctx: Ctx,
        _request: pb::TrackRequest,
    ) -> impl Future<Output = Result<pb::Acknowledgement, HandlerError<OrdersTrackError>>> + Send
    {
        ready(Err(unserved()))
    }

    fn r#move(
        &self,
        _ctx: Ctx,
        _request: pb::CancelOrderRequest,
    ) -> impl Future<Output = Result<pb::Acknowledgement, HandlerError<OrdersMoveError>>> + Send
    {
        ready(Err(unserved()))
    }
}

impl NoticesHandler for Matrix {
    fn announce(
        &self,
        _ctx: Ctx,
        request: pb::Total,
    ) -> impl Future<Output = Result<pb::Total, HandlerError<NoticesAnnounceError>>> + Send {
        ready(Ok(pb::Total {
            value: request.value + 1,
        }))
    }

    fn confirm(
        &self,
        _ctx: Ctx,
        _request: pb::Total,
    ) -> impl Future<Output = Result<pb::Total, HandlerError<NoticesConfirmError>>> + Send {
        ready(Err(unserved()))
    }
}

impl FeedHandler for Matrix {
    async fn watch(
        &self,
        _ctx: Ctx,
        request: pb::CancelOrderRequest,
        out: Sender<pb::OrderEvent>,
    ) -> Result<(), HandlerError<FeedWatchError>> {
        let count: u32 = request.order_id.parse().map_err(|_unparsable| unserved())?;
        for index in 0..count {
            out.send(event(&index.to_string())).await?;
        }
        Ok(())
    }

    async fn sync(
        &self,
        _ctx: Ctx,
        mut items: Incoming<pb::OrderEvent>,
    ) -> Result<pb::Digest, HandlerError<FeedSyncError>> {
        let mut events = 0;
        while let Some(item) = items.next().await {
            item?;
            events += 1;
        }
        Ok(pb::Digest { events })
    }

    async fn chat(
        &self,
        _ctx: Ctx,
        mut items: Incoming<pb::OrderEvent>,
        out: Sender<pb::OrderEvent>,
    ) -> Result<(), HandlerError<FeedChatError>> {
        while let Some(item) = items.next().await {
            out.send(event(&item?.status.to_uppercase())).await?;
        }
        Ok(())
    }
}

#[expect(
    clippy::print_stdout,
    reason = "the matrix reads the lines of a fixture from its standard output"
)]
fn say(line: &str) {
    println!("{line}");
}

#[expect(
    clippy::print_stderr,
    reason = "a fixture says why it failed on the stream the matrix collects for that"
)]
fn refused(why: &dyn std::fmt::Display) -> ExitCode {
    eprintln!("{why}");
    ExitCode::FAILURE
}
