//! What a node built by the composition root draws, with draws a test fixes: the ids of the spans and of the
//! progress reports it stores, and the time of the retries it decides; and the waits it hands the gateway.

use std::error::Error;
use std::future::{Future, IntoFuture};
use std::num::NonZeroU64;
use std::sync::Arc;
use std::time::Duration;

use ostrel::dev::settings::DevSettings;
use ostrel::node::draws::{BackoffDraw, Draws, SpanIdDraw};
use ostrel::node::embedding::Embedding;
use ostrel_backend::types::ExpiryKind;
use ostrel_backend::types::{
    Next, ReportId, Resolve, ResolveReason, ResolveTarget, SpanId, Target,
};
use ostrel_backend::{Clock, ManualClock, SystemClock};
use ostrel_core::armed_waits::{
    ATTACHMENT_POLL_LABEL, KEEPALIVE_LABEL, RETRY_TIMER_KIND, SESSION_CLAIM_LABEL, Waits,
    reaper_label,
};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::{Jitter, RetryOn};
use ostrel_sdk::{Ctx, HandlerError};
use ostrel_values::Ts;

use super::*;
use crate::stall::within;
use crate::tapped_backend::{Tap, TappedBackend};
use ostrel_contract_fixtures::example_contract::{
    DESCRIPTOR_SET, OrdersAmendError, OrdersCancelError, OrdersClient, OrdersCreateError,
    OrdersHandler, OrdersMoveError, OrdersReserveError, OrdersRestockError, OrdersTrackError,
    PACKAGE, pb,
};

type TestResult = Result<(), Box<dyn Error>>;

const PATIENCE: Duration = Duration::from_secs(40);

/// The number the fixed span id draw answers, which makes the span id of everything the node stores this one
/// plus one.
const DRAWN_SPAN_NUMBER: u64 = 41;
const DRAWN_ID: u64 = DRAWN_SPAN_NUMBER + 1;

fn drawn_span_number(_bound: NonZeroU64) -> u64 {
    DRAWN_SPAN_NUMBER
}

/// The lowest delay of the equal jitter: half the backoff.
fn the_lowest_delay(_bound: NonZeroU64) -> u64 {
    0
}

/// The first backoff of the retry rule the node is configured with, and the half of it the fixed draw gives.
const INITIAL_BACKOFF: &str = "10s";
const DRAWN_DELAY: Duration = Duration::from_secs(5);

/// More than the time after its instant a retry timer wakes, which the node's retry timers keep.
const TIMER_GRACE: Duration = Duration::from_secs(1);

const FIXED: Draws = Draws {
    backoff: BackoffDraw {
        below: &the_lowest_delay,
    },
    span_ids: SpanIdDraw {
        below: &drawn_span_number,
    },
};

fn drawn_id() -> NonZeroU64 {
    NonZeroU64::new(DRAWN_ID).expect("the drawn id is not zero")
}

/// A node that draws what [`FIXED`] says, whose Backend is tapped.
struct Drawing {
    node: Node,
    tap: Arc<Tap>,
    clock: Arc<ManualClock>,
}

impl Drawing {
    async fn start() -> Result<Self, Box<dyn Error>> {
        Self::start_with(|_settings| Ok(())).await
    }

    async fn start_with(
        adjust: impl FnOnce(&mut DevSettings) -> TestResult,
    ) -> Result<Self, Box<dyn Error>> {
        let clock = Arc::new(ManualClock::new(SystemClock.now()));
        let tap = Arc::new(Tap::default());
        let (embedding, bound) = Embedding::on(Arc::clone(&clock) as Arc<dyn Clock>);
        let tapped = Arc::clone(&tap);
        let embedding = embedding
            .drawing_by(FIXED)
            .decorating(Box::new(move |opened| {
                Box::new(TappedBackend::around(opened, tapped))
            }));
        let mut settings = DevSettings::built_in().on_free_ports();
        settings.config.housekeeping.reaper_interval = "1h".parse()?;
        let retry = &mut settings.config.defaults.op_policy.retry;
        retry.max_attempts = Some(3);
        retry.backoff.initial = Some(INITIAL_BACKOFF.parse()?);
        retry.backoff.multiplier = Some(2.0);
        retry.backoff.max = Some("1m".parse()?);
        retry.backoff.jitter = Some(Jitter::Equal);
        adjust(&mut settings)?;
        let node = Node::start_embedded(settings, embedding, bound).await?;
        node.push(PACKAGE, DESCRIPTOR_SET).await?;
        Ok(Self { node, tap, clock })
    }

    async fn responder(&self, handlers: Warehouse) -> Result<(Client, Responder), Box<dyn Error>> {
        let client = self.node.client().await?;
        let responder = Responder::start(
            client
                .serve(handlers.handlers()?)
                .group("warehouse")
                .capacity(1),
        )
        .await?;
        Ok((client, responder))
    }
}

/// What the handlers of `Orders/Create` do, and the other ops answer.
#[derive(Clone, Copy)]
enum Create {
    Answers,
    Reports,
    Fails,
    /// Tells `Hold::started` and never answers.
    Holds,
}

/// What a handler that holds its attempt tells the test.
#[derive(Default)]
struct Hold {
    started: tokio::sync::Notify,
}

struct Warehouse {
    create: Create,
    tap: Arc<Tap>,
    hold: Arc<Hold>,
}

impl OrdersHandler for Warehouse {
    fn create(
        &self,
        ctx: Ctx,
        request: pb::CreateOrderRequest,
    ) -> impl Future<Output = Result<pb::CreateOrderResponse, HandlerError<OrdersCreateError>>> + Send
    {
        let create = self.create;
        let tap = Arc::clone(&self.tap);
        let hold = Arc::clone(&self.hold);
        async move {
            match create {
                Create::Answers => {}
                Create::Reports => {
                    ctx.progress(Some(10), "packing");
                    tap.until(|tap| (!tap.reports.lock().unwrap().is_empty()).then_some(()))
                        .await;
                }
                Create::Fails => {
                    return Err(HandlerError::undeclared(std::io::Error::other("it broke")));
                }
                Create::Holds => {
                    hold.started.notify_one();
                    std::future::pending::<()>().await;
                }
            }
            Ok(pb::CreateOrderResponse {
                order_id: request.order_id,
            })
        }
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
        _request: pb::CancelOrderRequest,
    ) -> impl Future<Output = Result<pb::Acknowledgement, HandlerError<OrdersMoveError>>> + Send
    {
        std::future::ready(Ok(pb::Acknowledgement {}))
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

fn self_warehouse(drawing: &Drawing, create: Create) -> Warehouse {
    Warehouse {
        create,
        tap: Arc::clone(&drawing.tap),
        hold: Arc::new(Hold::default()),
    }
}

fn span_of(target: &Target) -> Option<SpanId> {
    match target {
        Target::Group { span_id, .. } | Target::Unassigned { span_id, .. } => Some(*span_id),
        Target::Broadcast { .. } => None,
    }
}

fn create_request() -> pb::CreateOrderRequest {
    pb::CreateOrderRequest {
        order_id: "order-1".to_owned(),
        ..pb::CreateOrderRequest::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_the_node_admits_and_the_attempt_it_dispatches_carry_the_span_ids_the_node_draws()
-> TestResult {
    let drawing = Drawing::start().await?;
    let (client, responder) = drawing
        .responder(self_warehouse(&drawing, Create::Answers))
        .await?;

    let answered = within(
        "the call being answered",
        PATIENCE,
        OrdersClient::new(&client)
            .create(create_request())
            .into_future(),
    )
    .await?;

    assert_eq!(
        answered
            .map_err(|error| error.to_string())
            .map(|created| created.order_id),
        Ok("order-1".to_owned())
    );
    let id = SpanId::from_nonzero(drawn_id());
    assert_eq!(*drawing.tap.admitted.lock().unwrap(), vec![id]);
    let dispatched = drawing
        .tap
        .dispatched
        .lock()
        .unwrap()
        .iter()
        .map(span_of)
        .collect::<Vec<_>>();
    assert_eq!(dispatched, vec![Some(id)]);
    responder.stop().await?;
    drawing.node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_progress_report_a_session_receives_carries_the_id_the_node_draws() -> TestResult {
    let drawing = Drawing::start().await?;
    let (client, responder) = drawing
        .responder(self_warehouse(&drawing, Create::Reports))
        .await?;

    let answered = within(
        "the call being answered",
        PATIENCE,
        OrdersClient::new(&client)
            .create(create_request())
            .into_future(),
    )
    .await?;

    assert_eq!(
        answered
            .map_err(|error| error.to_string())
            .map(|r| r.order_id),
        Ok("order-1".to_owned())
    );
    let reports = within(
        "the node storing the report",
        PATIENCE,
        drawing.tap.until(|tap| {
            let reports = tap.reports.lock().unwrap().clone();
            (!reports.is_empty()).then_some(reports)
        }),
    )
    .await?;
    assert_eq!(reports, vec![ReportId::from_nonzero(drawn_id())]);
    responder.stop().await?;
    drawing.node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_retry_of_a_result_the_responder_reported_is_timed_by_the_backoff_the_node_draws()
-> TestResult {
    let drawing = Drawing::start().await?;
    let (client, responder) = drawing
        .responder(self_warehouse(&drawing, Create::Fails))
        .await?;
    let asked_at = drawing.clock.now();

    let call = OrdersClient::new(&client)
        .create(create_request())
        .into_future();
    let completed = within(
        "the node completing the first attempt",
        PATIENCE,
        async {
            tokio::select! {
                completed = drawing.tap.until(|tap| tap.completed.lock().unwrap().first().cloned()) => completed,
                _answered = call => unreachable!("the call is retried, so it is not answered while the clock stands still"),
            }
        },
    )
    .await?;

    let retry_at = Ts::try_from(asked_at.unix_micros() + i64::try_from(DRAWN_DELAY.as_micros())?)?;
    assert_eq!(completed.1, Next::RetryAt(retry_at));
    responder.stop().await?;
    drawing.node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_attempt_dispatched_for_a_retry_carries_the_span_id_the_node_draws() -> TestResult {
    let drawing = Drawing::start().await?;
    let (client, responder) = drawing
        .responder(self_warehouse(&drawing, Create::Fails))
        .await?;

    let call = OrdersClient::new(&client)
        .create(create_request())
        .into_future();
    let dispatched = within("the node dispatching the retry", PATIENCE, async {
        tokio::select! {
            dispatched = async {
                drawing
                    .tap
                    .until(|tap| tap.completed.lock().unwrap().first().map(|_| ()))
                    .await;
                drawing.clock.advance(DRAWN_DELAY + TIMER_GRACE).expect("the clock moves forward");
                drawing
                    .tap
                    .until(|tap| {
                        let dispatched = tap.dispatched.lock().unwrap();
                        (dispatched.len() == 2).then(|| dispatched.iter().map(span_of).collect::<Vec<_>>())
                    })
                    .await
            } => dispatched,
            _answered = call => unreachable!("the call is retried until the attempts are used up, which no clock move reaches"),
        }
    })
    .await?;

    let id = SpanId::from_nonzero(drawn_id());
    assert_eq!(dispatched, vec![Some(id), Some(id)]);
    responder.stop().await?;
    drawing.node.shutdown().await?;
    Ok(())
}

/// The labels of the loops asleep on the node's clock whose label starts with `kind:`.
fn asleep_of_kind(kind: &str) -> Vec<String> {
    let prefix = format!("{kind}:");
    Waits::process()
        .snapshot()
        .into_iter()
        .filter(|(slot, armed)| slot.label.starts_with(&prefix) && armed.asleep)
        .map(|(slot, _armed)| slot.to_string())
        .collect()
}

/// Waits until a loop of `kind` that was not asleep in `before` is, and answers its label.
async fn until_a_new_loop_of_kind_sleeps(kind: &str, before: &[String]) -> String {
    loop {
        if let Some(label) = asleep_of_kind(kind)
            .into_iter()
            .find(|label| !before.contains(label))
        {
            return label;
        }
        tokio::task::yield_now().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_gateway_of_a_node_sleeps_on_the_clock_of_the_node_in_the_keepalive_of_a_call_the_read_of_it_and_the_claim_of_a_session()
-> TestResult {
    let drawing = Drawing::start().await?;
    let client = drawing.node.client().await?;
    let keepalives = asleep_of_kind(KEEPALIVE_LABEL);
    let reads = asleep_of_kind(ATTACHMENT_POLL_LABEL);
    let claims = asleep_of_kind(SESSION_CLAIM_LABEL);

    let call = tokio::spawn(
        OrdersClient::new(&client)
            .create(create_request())
            .into_future(),
    );
    let keepalive = within(
        "the keepalive of the call stream sleeping",
        PATIENCE,
        until_a_new_loop_of_kind_sleeps(KEEPALIVE_LABEL, &keepalives),
    )
    .await?;
    let read = within(
        "the read of the call stream sleeping",
        PATIENCE,
        until_a_new_loop_of_kind_sleeps(ATTACHMENT_POLL_LABEL, &reads),
    )
    .await?;
    call.abort();
    let (_client, responder) = drawing
        .responder(self_warehouse(&drawing, Create::Answers))
        .await?;
    let claim = within(
        "the claim of the session sleeping",
        PATIENCE,
        until_a_new_loop_of_kind_sleeps(SESSION_CLAIM_LABEL, &claims),
    )
    .await?;

    assert!(keepalive.starts_with("keepalive:"), "{keepalive}");
    assert!(read.starts_with("attachment-poll:"), "{read}");
    assert!(claim.starts_with("session-claim:"), "{claim}");
    responder.stop().await?;
    drawing.node.shutdown().await?;
    Ok(())
}

fn due_after_the_drawn_delay(asked_at: Ts) -> Result<Ts, Box<dyn Error>> {
    Ok(Ts::try_from(
        asked_at.unix_micros() + i64::try_from(DRAWN_DELAY.as_micros())?,
    )?)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_retry_admission_schedules_for_a_call_no_responder_took_is_dispatched_by_the_nodes_timer_at_its_instant()
-> TestResult {
    let drawing = Drawing::start().await?;
    let client = drawing.node.client().await?;
    let asked_at = drawing.clock.now();
    let call = tokio::spawn(
        OrdersClient::new(&client)
            .create(create_request())
            .into_future(),
    );
    let first = within(
        "the node ending the first attempt",
        PATIENCE,
        drawing
            .tap
            .until(|tap| tap.resolved.lock().unwrap().first().cloned()),
    )
    .await?;
    assert_eq!(
        first.next,
        Next::RetryAt(due_after_the_drawn_delay(asked_at)?)
    );
    let (_responder_client, responder) = drawing
        .responder(self_warehouse(&drawing, Create::Answers))
        .await?;

    drawing
        .clock
        .advance(DRAWN_DELAY + TIMER_GRACE)
        .expect("the clock moves forward");
    let dispatched = within(
        "the node dispatching the retry",
        PATIENCE,
        drawing.tap.until(|tap| {
            let dispatched = tap.dispatched.lock().unwrap();
            (!dispatched.is_empty()).then(|| dispatched.iter().map(span_of).collect::<Vec<_>>())
        }),
    )
    .await?;

    assert_eq!(dispatched, vec![Some(SpanId::from_nonzero(drawn_id()))]);
    call.abort();
    responder.stop().await?;
    drawing.node.shutdown().await?;
    Ok(())
}

/// The longest a reaper waits for its next pass on the node's reaper interval of one hour: the interval, moved by
/// up to a fifth of itself.
const LONGEST_REAPER_WAIT: Duration = Duration::from_mins(72);

/// Waits until the reaper of `kind` is registered with the node's clock, so that a move of the clock reaches its
/// pass whatever the draw of its interval.
async fn until_the_reaper_sleeps(kind: ExpiryKind) {
    let label = reaper_label(kind).to_string();
    while !Waits::process()
        .snapshot()
        .iter()
        .any(|(slot, armed)| slot.label == label && armed.asleep)
    {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_retry_a_reaper_schedules_for_an_invocation_nobody_claimed_is_dispatched_by_the_nodes_timer_at_its_instant()
-> TestResult {
    let drawing = Drawing::start_with(|settings| {
        let policy = &mut settings.config.defaults.op_policy;
        policy.timeout = Some("3h".parse()?);
        policy.wait_for_responder = Some("10s".parse()?);
        policy.idempotency.window = Some("4h".parse()?);
        Ok(())
    })
    .await?;
    let client = drawing.node.client().await?;
    let call = tokio::spawn(
        OrdersClient::new(&client)
            .create(create_request())
            .into_future(),
    );
    within(
        "the reaper of unclaimed invocations asleep",
        PATIENCE,
        until_the_reaper_sleeps(ExpiryKind::Queue),
    )
    .await?;
    within(
        "the Backend queueing the invocation",
        PATIENCE,
        drawing
            .tap
            .until(|tap| (!tap.dispatches_made.lock().unwrap().is_empty()).then_some(())),
    )
    .await?;

    drawing
        .clock
        .advance(LONGEST_REAPER_WAIT)
        .expect("the clock moves forward");
    let ended = within(
        "the node ending the unclaimed invocation",
        PATIENCE,
        drawing
            .tap
            .until(|tap| tap.resolved.lock().unwrap().first().cloned()),
    )
    .await?;
    let ended_at = drawing.clock.now();
    assert_eq!(
        ended.next,
        Next::RetryAt(due_after_the_drawn_delay(ended_at)?)
    );
    let (_responder_client, responder) = drawing
        .responder(self_warehouse(&drawing, Create::Answers))
        .await?;

    drawing
        .clock
        .advance(DRAWN_DELAY + TIMER_GRACE)
        .expect("the clock moves forward");
    let dispatched = within(
        "the node dispatching the retry",
        PATIENCE,
        drawing.tap.until(|tap| {
            let dispatched = tap.dispatched.lock().unwrap();
            (dispatched.len() == 2).then(|| dispatched.iter().map(span_of).collect::<Vec<_>>())
        }),
    )
    .await?;

    let id = SpanId::from_nonzero(drawn_id());
    assert_eq!(dispatched, vec![Some(id), Some(id)]);
    call.abort();
    responder.stop().await?;
    drawing.node.shutdown().await?;
    Ok(())
}

/// Half of the second backoff of the retry rule the node is configured with, which the fixed draw gives.
const SECOND_DRAWN_DELAY: Duration = Duration::from_secs(10);

/// A node whose first retry the timer dispatched and whose attempt ended before any responder claimed it, so
/// that it scheduled the second retry. Answers the drawing, the call, and the retry the dispatch scheduled.
struct TimerRetried {
    drawing: Drawing,
    call: tokio::task::JoinHandle<()>,
    scheduled: Resolve,
}

async fn until_the_timers_dispatch_ends_before_a_claim() -> Result<TimerRetried, Box<dyn Error>> {
    let drawing = Drawing::start().await?;
    let client = drawing.node.client().await?;
    let call = tokio::spawn({
        let call = OrdersClient::new(&client).create(create_request());
        async move {
            drop(call.into_future().await);
        }
    });
    within(
        "the node ending the first attempt",
        PATIENCE,
        drawing
            .tap
            .until(|tap| tap.resolved.lock().unwrap().first().cloned()),
    )
    .await?;

    drawing
        .clock
        .advance(DRAWN_DELAY + TIMER_GRACE)
        .expect("the clock moves forward");
    let scheduled = within(
        "the node ending the attempt its timer dispatched",
        PATIENCE,
        drawing
            .tap
            .until(|tap| tap.resolved.lock().unwrap().get(1).cloned()),
    )
    .await?;
    Ok(TimerRetried {
        drawing,
        call,
        scheduled,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_retry_the_nodes_timer_dispatch_schedules_is_timed_by_the_backoff_the_node_draws()
-> TestResult {
    let retried = until_the_timers_dispatch_ends_before_a_claim().await?;

    let due = Ts::try_from(
        retried.drawing.clock.now().unix_micros() + i64::try_from(SECOND_DRAWN_DELAY.as_micros())?,
    )?;
    assert_eq!(retried.scheduled.next, Next::RetryAt(due));
    retried.call.abort();
    retried.drawing.node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_retry_the_nodes_timer_dispatch_schedules_is_dispatched_by_the_nodes_timer_at_its_instant()
-> TestResult {
    let retried = until_the_timers_dispatch_ends_before_a_claim().await?;
    let drawing = &retried.drawing;
    let (_responder_client, responder) = drawing
        .responder(self_warehouse(drawing, Create::Answers))
        .await?;

    drawing
        .clock
        .advance(SECOND_DRAWN_DELAY + TIMER_GRACE)
        .expect("the clock moves forward");
    let dispatched = within(
        "the node dispatching the second retry",
        PATIENCE,
        drawing.tap.until(|tap| {
            let dispatched = tap.dispatched.lock().unwrap();
            (!dispatched.is_empty()).then(|| dispatched.iter().map(span_of).collect::<Vec<_>>())
        }),
    )
    .await?;

    assert_eq!(dispatched, vec![Some(SpanId::from_nonzero(drawn_id()))]);
    retried.call.abort();
    responder.stop().await?;
    retried.drawing.node.shutdown().await?;
    Ok(())
}

/// The call a resolution is about.
fn call_of(target: &ResolveTarget) -> CallId {
    match target {
        ResolveTarget::Attempt(attempt) => attempt.call_id,
        ResolveTarget::Branch { call_id, .. } | ResolveTarget::Unclaimed { call_id, .. } => {
            *call_id
        }
        ResolveTarget::Call(call_id) => *call_id,
    }
}

/// Waits until the timer of the retry of `call_id` is asleep on the node's clock, so that a move of the clock
/// reaches it.
async fn until_the_timer_of_the_retry_sleeps(call_id: CallId) {
    let prefix = format!("{RETRY_TIMER_KIND}:{call_id}/");
    while !Waits::process()
        .snapshot()
        .iter()
        .any(|(slot, armed)| slot.label.starts_with(&prefix) && armed.asleep)
    {
        tokio::task::yield_now().await;
    }
}

/// Moves the clock to the instant of the retry the first backoff draws and past the grace its timer keeps, once
/// the timer of the retry of `call_id` sleeps, and answers the spans of the attempts the node has dispatched
/// once `attempts` of them have.
async fn until_the_timer_dispatches(
    drawing: &Drawing,
    call_id: CallId,
    attempts: usize,
) -> Result<Vec<Option<SpanId>>, Box<dyn Error>> {
    within(
        "the timer of the retry asleep",
        PATIENCE,
        until_the_timer_of_the_retry_sleeps(call_id),
    )
    .await?;
    drawing
        .clock
        .advance(DRAWN_DELAY + TIMER_GRACE)
        .expect("the clock moves forward");
    Ok(within(
        "the node dispatching the retry",
        PATIENCE,
        drawing.tap.until(|tap| {
            let dispatched = tap.dispatched.lock().unwrap();
            (dispatched.len() == attempts)
                .then(|| dispatched.iter().map(span_of).collect::<Vec<_>>())
        }),
    )
    .await?)
}

/// The op policy of a node whose attempts end with their responder and are retried, on a clock whose one move
/// reaches every reaper and no lease is renewed by a heartbeat: the responder beats on real time, so its
/// interval is set out of reach of the failure bound of the steps around the kill, and the lease outlives it
/// and ends within the move.
fn retrying_a_lost_attempt(settings: &mut DevSettings) -> TestResult {
    settings.config.responders.heartbeat_interval = "15m".parse()?;
    settings.config.responders.lease_ttl = "1h".parse()?;
    let policy = &mut settings.config.defaults.op_policy;
    policy.timeout = Some("3h".parse()?);
    policy.idempotency.window = Some("4h".parse()?);
    policy.max_redeliveries = Some(0);
    Ok(())
}

/// A node whose first attempt of an `Orders/Create` a responder held and whose lease ran out with the responder
/// that was killed, and what the node resolved that attempt with.
struct LeaseLost {
    drawing: Drawing,
    call: tokio::task::JoinHandle<()>,
    lost: Resolve,
    _responder_client: Client,
}

async fn until_the_lease_of_a_held_attempt_is_lost() -> Result<LeaseLost, Box<dyn Error>> {
    let drawing = Drawing::start_with(retrying_a_lost_attempt).await?;
    let warehouse = self_warehouse(&drawing, Create::Holds);
    let hold = Arc::clone(&warehouse.hold);
    let (client, responder) = drawing.responder(warehouse).await?;
    let call = tokio::spawn({
        let call = OrdersClient::new(&client).create(create_request());
        async move {
            drop(call.into_future().await);
        }
    });
    within(
        "the handler holding the attempt",
        PATIENCE,
        hold.started.notified(),
    )
    .await?;
    within(
        "the reaper of attempt leases asleep",
        PATIENCE,
        until_the_reaper_sleeps(ExpiryKind::AttemptLease),
    )
    .await?;
    responder.killed().await?;

    drawing
        .clock
        .advance(LONGEST_REAPER_WAIT)
        .expect("the clock moves forward");
    let lost = within(
        "the node ending the attempt whose lease ran out",
        PATIENCE,
        drawing.tap.until(|tap| {
            tap.resolved
                .lock()
                .unwrap()
                .iter()
                .find(|resolve| matches!(resolve.reason, ResolveReason::AttemptLost))
                .cloned()
        }),
    )
    .await?;
    Ok(LeaseLost {
        drawing,
        call,
        lost,
        _responder_client: client,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_retry_the_node_decides_on_a_lost_lease_is_timed_by_the_backoff_the_node_draws()
-> TestResult {
    let lease_lost = until_the_lease_of_a_held_attempt_is_lost().await?;

    let due = due_after_the_drawn_delay(lease_lost.drawing.clock.now())?;
    assert_eq!(lease_lost.lost.next, Next::RetryAt(due));
    lease_lost.call.abort();
    lease_lost.drawing.node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_retry_the_node_decides_on_a_lost_lease_is_dispatched_by_the_nodes_timer_at_its_instant()
-> TestResult {
    let lease_lost = until_the_lease_of_a_held_attempt_is_lost().await?;
    let drawing = &lease_lost.drawing;
    let (_responder_client, responder) = drawing
        .responder(self_warehouse(drawing, Create::Answers))
        .await?;

    let dispatched =
        until_the_timer_dispatches(drawing, call_of(&lease_lost.lost.target), 2).await?;

    let id = SpanId::from_nonzero(drawn_id());
    assert_eq!(dispatched, vec![Some(id), Some(id)]);
    lease_lost.call.abort();
    responder.stop().await?;
    lease_lost.drawing.node.shutdown().await?;
    Ok(())
}

/// The op policy of a node whose calls wait for a responder for ten seconds and retry a wait that found none.
fn retrying_an_ended_wait(settings: &mut DevSettings) -> TestResult {
    let policy = &mut settings.config.defaults.op_policy;
    policy.timeout = Some("3h".parse()?);
    policy.idempotency.window = Some("4h".parse()?);
    policy.wait_for_responder = Some("10s".parse()?);
    policy.retry.retry_on = vec![RetryOn::NoResponders];
    Ok(())
}

/// A node whose `Orders/Move`, an op delivered at most once and so one that waits for a responder where it is,
/// found none until the end of its wait, and what the node resolved the call with.
struct WaitEnded {
    drawing: Drawing,
    call: tokio::task::JoinHandle<()>,
    ended: Resolve,
}

async fn until_the_wait_of_a_call_ends() -> Result<WaitEnded, Box<dyn Error>> {
    let drawing = Drawing::start_with(retrying_an_ended_wait).await?;
    let client = drawing.node.client().await?;
    let call = tokio::spawn({
        let call = OrdersClient::new(&client).r#move(pb::CancelOrderRequest {
            order_id: "order-1".to_owned(),
        });
        async move {
            drop(call.into_future().await);
        }
    });
    within(
        "the Backend holding the call waiting",
        PATIENCE,
        drawing
            .tap
            .until(|tap| (!tap.waits_made.lock().unwrap().is_empty()).then_some(())),
    )
    .await?;
    within(
        "the reaper of waits asleep",
        PATIENCE,
        until_the_reaper_sleeps(ExpiryKind::Wait),
    )
    .await?;

    drawing
        .clock
        .advance(LONGEST_REAPER_WAIT)
        .expect("the clock moves forward");
    let ended = within(
        "the node ending the wait",
        PATIENCE,
        drawing.tap.until(|tap| {
            tap.resolved
                .lock()
                .unwrap()
                .iter()
                .find(|resolve| matches!(resolve.reason, ResolveReason::WaitExpired))
                .cloned()
        }),
    )
    .await?;
    Ok(WaitEnded {
        drawing,
        call,
        ended,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_retry_the_node_decides_where_the_wait_for_a_responder_ends_is_timed_by_the_backoff_the_node_draws()
-> TestResult {
    let waited = until_the_wait_of_a_call_ends().await?;

    let due = due_after_the_drawn_delay(waited.drawing.clock.now())?;
    assert_eq!(waited.ended.next, Next::RetryAt(due));
    waited.call.abort();
    waited.drawing.node.shutdown().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_retry_the_node_decides_where_the_wait_for_a_responder_ends_is_dispatched_by_the_nodes_timer_at_its_instant()
-> TestResult {
    let waited = until_the_wait_of_a_call_ends().await?;
    let drawing = &waited.drawing;
    let (_responder_client, responder) = drawing
        .responder(self_warehouse(drawing, Create::Answers))
        .await?;

    let dispatched = until_the_timer_dispatches(drawing, call_of(&waited.ended.target), 1).await?;

    assert_eq!(dispatched, vec![Some(SpanId::from_nonzero(drawn_id()))]);
    waited.call.abort();
    responder.stop().await?;
    waited.drawing.node.shutdown().await?;
    Ok(())
}
