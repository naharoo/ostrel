//! A stream through a real node: the generated `FeedClient` calls and the generated `FeedHandler` of a
//! responder, on the in-memory Backend, each ordering held open by what the responder or the caller has not
//! yet done (a handler that has not read, a consumer that has not polled), never by waiting.

use std::error::Error;
use std::future::{Future, poll_fn};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::Poll;

use ostrel_sdk::{
    CallError, Cancelled, Client, Ctx, HandlerError, Incoming, OutcomeCode, Sender, Stream,
};
use tokio::sync::{Semaphore, watch};

use crate::node::{Node, Responder};
use crate::stall::{PATIENCE, Stalled, within};
use ostrel_contract_fixtures::example_contract::{
    DESCRIPTOR_SET, FeedChatError, FeedClient, FeedHandler, FeedSyncError, FeedWatchError, PACKAGE,
    pb,
};

type TestResult = Result<(), Box<dyn Error>>;

/// The window the example contract gives each op of the service: a Responder may have this many items in
/// flight to a caller that has taken none.
const WINDOW: usize = 4;

fn event(text: &str) -> pb::OrderEvent {
    pb::OrderEvent {
        order_id: "order".to_owned(),
        status: text.to_owned(),
    }
}

/// What a responder did, for a test to wait on.
struct Scripted {
    /// How many items `watch` has written, which a test waits on instead of on time.
    sent: watch::Sender<usize>,
    /// What `sync` waits for before it reads its first item.
    gate: Arc<Semaphore>,
    /// Why the call of `watch` was stopped, once it was.
    stopped: watch::Sender<Option<Cancelled>>,
    /// Set once the handler of `forever` runs, which a test waits on before it cancels.
    started: watch::Sender<bool>,
    /// Set once `sync` runs, which holds its call and so the Responder's credit until the gate opens.
    syncing: watch::Sender<bool>,
}

impl Scripted {
    fn new() -> (Arc<Self>, Watched) {
        let (sent, sent_rx) = watch::channel(0);
        let (stopped, stopped_rx) = watch::channel(None);
        let (started, started_rx) = watch::channel(false);
        let (syncing, syncing_rx) = watch::channel(false);
        let gate = Arc::new(Semaphore::new(0));
        (
            Arc::new(Self {
                sent,
                gate: Arc::clone(&gate),
                stopped,
                started,
                syncing,
            }),
            Watched {
                sent: sent_rx,
                stopped: stopped_rx,
                started: started_rx,
                syncing: syncing_rx,
                gate,
            },
        )
    }
}

struct Watched {
    sent: watch::Receiver<usize>,
    stopped: watch::Receiver<Option<Cancelled>>,
    started: watch::Receiver<bool>,
    syncing: watch::Receiver<bool>,
    gate: Arc<Semaphore>,
}

impl Watched {
    async fn until_sent(&mut self, count: usize) -> Result<usize, Box<dyn Error>> {
        let reached = within(
            "the responder writing its items",
            PATIENCE,
            self.sent.wait_for(|sent| *sent >= count),
        )
        .await??;
        Ok(*reached)
    }
}

struct Handler(Arc<Scripted>);

impl FeedHandler for Handler {
    /// Writes as many items as the request's `order_id` says, then ends; `forever` holds the call open until it
    /// is stopped.
    async fn watch(
        &self,
        ctx: Ctx,
        request: pb::CancelOrderRequest,
        out: Sender<pb::OrderEvent>,
    ) -> Result<(), HandlerError<FeedWatchError>> {
        if request.order_id == "forever" {
            self.0.started.send_replace(true);
            let why = ctx.cancelled().await;
            self.0.stopped.send_replace(Some(why));
            return Err(ctx.cancelled_error());
        }
        let count: usize = request.order_id.parse().map_err(HandlerError::undeclared)?;
        for number in 0..count {
            out.send(event(&number.to_string())).await?;
            self.0.sent.send_modify(|sent| *sent += 1);
        }
        Ok(())
    }

    async fn sync(
        &self,
        _ctx: Ctx,
        mut items: Incoming<pb::OrderEvent>,
    ) -> Result<pb::Digest, HandlerError<FeedSyncError>> {
        self.0.syncing.send_replace(true);
        self.0
            .gate
            .acquire()
            .await
            .map_err(HandlerError::undeclared)?
            .forget();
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
            let item = item?;
            out.send(event(&item.status.to_uppercase())).await?;
        }
        Ok(())
    }
}

struct Rig {
    node: Node,
    client: Client,
    script: Arc<Scripted>,
    responder: Option<Responder>,
    watched: Watched,
}

/// A node with the feed contract pushed and no Responder serving it yet.
async fn unserved_rig() -> Result<Rig, Box<dyn Error>> {
    let node = Node::start().await?;
    node.push(PACKAGE, DESCRIPTOR_SET).await?;
    let client = node.client().await?;
    let (script, watched) = Scripted::new();
    Ok(Rig {
        node,
        client,
        script,
        responder: None,
        watched,
    })
}

async fn rig() -> Result<Rig, Box<dyn Error>> {
    let mut rig = unserved_rig().await?;
    rig.serve().await?;
    Ok(rig)
}

impl Rig {
    async fn serve(&mut self) -> TestResult {
        self.serve_with_capacity(4).await
    }

    async fn serve_with_capacity(&mut self, capacity: u32) -> TestResult {
        let responder = Responder::start(
            self.client
                .serve(Handler(Arc::clone(&self.script)).handlers())
                .group("feeds")
                .capacity(capacity),
        )
        .await?;
        self.responder = Some(responder);
        Ok(())
    }

    async fn finish(self) -> TestResult {
        if let Some(responder) = self.responder {
            responder.stop().await?;
        }
        self.node.shutdown().await?;
        Ok(())
    }
}

async fn next<S: Stream + Unpin>(stream: &mut S) -> Result<Option<S::Item>, Stalled> {
    within(
        "the next item",
        PATIENCE,
        poll_fn(|cx| Pin::new(&mut *stream).poll_next(cx)),
    )
    .await
}

fn watch_of(items: &str) -> pb::CancelOrderRequest {
    pb::CancelOrderRequest {
        order_id: items.to_owned(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_stream_delivers_its_items_in_order_and_ends_with_the_call() -> TestResult {
    let rig = rig().await?;
    let mut events = FeedClient::new(&rig.client).watch(watch_of("3")).await?;

    let mut statuses = Vec::new();
    while let Some(item) = next(&mut events).await? {
        statuses.push(item?.status);
    }

    assert_eq!(statuses, ["0", "1", "2"]);
    rig.finish().await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_consumer_that_has_not_polled_leaves_the_responders_send_waiting_and_taking_an_item_releases_one()
-> TestResult {
    let mut rig = rig().await?;
    let mut events = FeedClient::new(&rig.client).watch(watch_of("10")).await?;

    // Liveness only: the responder reaches the window. That no fifth item is written before one is taken is
    // proved where a send can be held open (the responder's session tests) and by the mutation runs of this
    // test, not by a count read here.
    rig.watched.until_sent(WINDOW).await?;
    let first = next(&mut events).await?.expect("an item")?;
    assert_eq!(first.status, "0");
    rig.watched.until_sent(WINDOW + 1).await?;

    let mut taken = 1;
    while let Some(item) = next(&mut events).await? {
        item?;
        taken += 1;
    }
    assert_eq!(taken, 10);
    rig.finish().await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_request_counts_the_items_it_was_sent_once_the_caller_half_closed() -> TestResult {
    let rig = rig().await?;
    rig.watched.gate.add_permits(1);
    let (mut tx, response) = FeedClient::new(&rig.client).sync().open().await?;

    for number in 0..3 {
        tx.send(event(&number.to_string())).await?;
    }
    tx.close()?;

    let digest = within("the response", PATIENCE, response).await??;
    assert_eq!(digest.events, 3);
    rig.finish().await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sender_whose_window_is_full_waits_until_the_responder_reads() -> TestResult {
    let rig = rig().await?;
    let (mut tx, response) = FeedClient::new(&rig.client).sync().open().await?;
    for number in 0..WINDOW {
        tx.send(event(&number.to_string())).await?;
    }
    {
        let mut fifth = pin!(tx.send(event("fifth")));
        let polled = poll_fn(|cx| Poll::Ready(fifth.as_mut().poll(cx))).await;
        assert!(
            polled.is_pending(),
            "the responder has read nothing, so no credit can have come"
        );

        rig.watched.gate.add_permits(1);

        within("the fifth send", PATIENCE, fifth).await??;
    }
    tx.close()?;
    let digest = within("the response", PATIENCE, response).await??;
    assert_eq!(digest.events, 5);
    rig.finish().await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_channel_answers_each_item_and_ends_after_the_caller_half_closes() -> TestResult {
    let rig = rig().await?;
    let (mut tx, mut answers) = FeedClient::new(&rig.client).chat().open().await?;

    tx.send(event("one")).await?;
    assert_eq!(next(&mut answers).await?.expect("an answer")?.status, "ONE");
    tx.send(event("two")).await?;
    assert_eq!(next(&mut answers).await?.expect("an answer")?.status, "TWO");
    tx.close()?;

    assert!(next(&mut answers).await?.is_none());
    rig.finish().await
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_stream_stops_the_handler_with_the_reason_and_ends_the_stream_cancelled()
-> TestResult {
    let mut rig = rig().await?;
    let mut events = FeedClient::new(&rig.client)
        .watch(watch_of("forever"))
        .await?;
    within(
        "the handler starting",
        PATIENCE,
        rig.watched.started.wait_for(|started| *started),
    )
    .await??;

    let answered = events.cancel("enough").await;
    assert!(answered.is_ok(), "{answered:?}");
    let ended = next(&mut events).await?.expect("the end of the call");

    let Err(CallError::Ostrel(failure)) = ended else {
        panic!("the stream ends with the outcome of a cancel, got {ended:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::Cancelled);
    let stopped = within(
        "the handler stopping",
        PATIENCE,
        rig.watched.stopped.wait_for(Option::is_some),
    )
    .await??
    .clone();
    assert_eq!(
        stopped,
        Some(Cancelled::Requested {
            reason: "enough".to_owned()
        })
    );
    rig.finish().await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stream_cancelled_before_any_responder_claims_it_ends_cancelled_and_its_handler_never_runs()
-> TestResult {
    let mut rig = unserved_rig().await?;
    rig.serve_with_capacity(1).await?;
    let (mut tx, response) = FeedClient::new(&rig.client).sync().open().await?;
    within(
        "the only credit being taken",
        PATIENCE,
        rig.watched.syncing.wait_for(|syncing| *syncing),
    )
    .await??;
    let mut events = FeedClient::new(&rig.client)
        .watch(watch_of("forever"))
        .await?;

    let answered = events.cancel("enough").await;
    assert!(answered.is_ok(), "{answered:?}");
    let ended = next(&mut events).await?.expect("the end of the call");
    let Err(CallError::Ostrel(failure)) = ended else {
        panic!("the stream ends with the outcome of a cancel, got {ended:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::Cancelled);

    // The credit comes back and a later call completes through the Responder: it could have claimed the
    // cancelled call by now, and its handler never ran.
    rig.watched.gate.add_permits(1);
    tx.close()?;
    let digest = within("the response", PATIENCE, response).await??;
    assert_eq!(digest.events, 0);
    let mut later = FeedClient::new(&rig.client).watch(watch_of("1")).await?;
    let mut statuses = Vec::new();
    while let Some(item) = next(&mut later).await? {
        statuses.push(item?.status);
    }
    assert_eq!(statuses, ["0"]);
    assert!(
        !*rig.watched.started.borrow(),
        "the handler of a call cancelled before its claim must never run"
    );
    rig.finish().await
}
