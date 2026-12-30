//! The three streaming patterns through the Rust SDK on real nodes: the generated `FeedClient` of a caller on
//! one node and the generated `FeedHandler` of a responder process on another, and what each side is told
//! when the stream's Session or node is lost. What the responder's handlers do is read from the events the
//! responder process says, never from time.

use ostrel_contract_fixtures::example_contract::{Feed, FeedClient, pb};
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_sdk::{CallError, OutcomeCode, Stream};

use std::time::Duration;

use ostrel_backend::types::ExpiryKind;

use crate::support::{
    Test, cluster_serving_contracts, cluster_with, on_a_manual_clock, the_only_call,
    until_call_watched, with_tokens_out_of_reach_of_the_clock,
};

/// How long a node lets an attempt that was told to stop run on before it counts as gone.
const STOP_GRACE: Duration = Duration::from_secs(10);

/// A move of the clock past `STOP_GRACE` that stays inside the lease of a node (fifteen seconds).
const PAST_THE_STOP_GRACE: Duration = Duration::from_secs(11);

fn event(text: &str) -> pb::OrderEvent {
    pb::OrderEvent {
        order_id: "order".to_owned(),
        status: text.to_owned(),
    }
}

fn watch(items: &str) -> pb::CancelOrderRequest {
    pb::CancelOrderRequest {
        order_id: items.to_owned(),
    }
}

async fn next<S: Stream + Unpin>(
    stream: &mut S,
) -> Result<Option<S::Item>, ostrel_e2e::wait::Stalled> {
    bounded(
        "the next item",
        GRACE,
        std::future::poll_fn(|cx| std::pin::Pin::new(&mut *stream).poll_next(cx)),
    )
    .await
}

/// A caller on the first node and a Responder on the last of `nodes` nodes, with every pattern completed.
async fn each_pattern_completes_through_the_sdk(nodes: usize) -> Test {
    let cluster = cluster_serving_contracts(nodes).await?;
    let responder = cluster.feed_responder(nodes - 1, "feeders", 4)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let feed = FeedClient::new(&caller);

    let mut events = feed.watch(watch("3")).await?;
    let mut statuses = Vec::new();
    while let Some(item) = next(&mut events).await? {
        statuses.push(item?.status);
    }
    assert_eq!(statuses, ["0", "1", "2"]);

    let (mut tx, response) = feed.sync().open().await?;
    for number in 0..3 {
        tx.send(event(&number.to_string())).await?;
    }
    tx.close()?;
    assert_eq!(bounded("the response", GRACE, response).await??.events, 3);

    let (mut tx, mut answers) = feed.chat().open().await?;
    tx.send(event("one")).await?;
    let answer = next(&mut answers)
        .await?
        .ok_or("the channel ended before it answered")?;
    assert_eq!(answer?.status, "ONE");
    tx.close()?;
    assert!(next(&mut answers).await?.is_none());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn each_pattern_completes_through_the_sdk_across_two_nodes() -> Test {
    Box::pin(each_pattern_completes_through_the_sdk(2)).await
}

#[tokio::test(flavor = "multi_thread")]
async fn each_pattern_completes_through_the_sdk_across_three_nodes() -> Test {
    Box::pin(each_pattern_completes_through_the_sdk(3)).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_killed_mid_stream_ends_the_callers_stream_interrupted_and_it_is_not_recovered()
-> Test {
    let mut options = on_a_manual_clock(2);
    options.timing.stop_grace = Some(STOP_GRACE);
    let cluster = cluster_with(with_tokens_out_of_reach_of_the_clock(options)).await?;
    let mut responder = cluster.feed_responder(1, "feeders", 4)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let mut events = FeedClient::new(&caller).watch(watch("forever")).await?;
    responder
        .event("the handler starting", "started forever", GRACE)
        .await?;
    let session = cluster.session_serving(Feed::WATCH, "feeders").await?;
    until_call_watched(&cluster, 0, the_only_call(&cluster).await?).await?;

    cluster
        .kill_responder(&mut responder, None, &session)
        .await?;
    // The Session's end interrupts the stream, and the attempt nobody ends is given up at its stop grace.
    cluster
        .advance_clock_past_a_node_lease(PAST_THE_STOP_GRACE)
        .await?;
    cluster.until_reapers_passed(ExpiryKind::StopGrace).await?;
    let ended = next(&mut events).await?.expect("the end of the call");

    let Err(CallError::Ostrel(failure)) = ended else {
        panic!("the stream ends with the outcome the node decided, got {ended:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::StreamInterrupted);
    assert!(next(&mut events).await?.is_none(), "the stream stays ended");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_handler_of_a_stream_whose_node_died_is_told_its_session_was_lost() -> Test {
    let mut cluster = cluster_serving_contracts(2).await?;
    let responder = cluster.feed_responder(1, "feeders", 4)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let _events = FeedClient::new(&caller).watch(watch("forever")).await?;
    responder
        .event("the handler starting", "started forever", GRACE)
        .await?;

    cluster.nodes[1].kill().await?;

    responder
        .event(
            "the handler being told the session was lost",
            "stopped session-lost",
            GRACE,
        )
        .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_stream_tells_the_handler_it_was_requested_and_the_caller_cancelled() -> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let responder = cluster.feed_responder(1, "feeders", 4)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let mut events = FeedClient::new(&caller).watch(watch("forever")).await?;
    responder
        .event("the handler starting", "started forever", GRACE)
        .await?;

    events.cancel("enough").await?;
    let ended = next(&mut events).await?.expect("the end of the call");

    let Err(CallError::Ostrel(failure)) = ended else {
        panic!("the stream ends with the outcome of a cancel, got {ended:?}");
    };
    assert_eq!(failure.code(), OutcomeCode::Cancelled);
    responder
        .event(
            "the handler being told it was cancelled",
            "stopped requested",
            GRACE,
        )
        .await?;
    Ok(())
}

/// A Feed Responder of this process whose `watch` writes one item over the largest the op allows (1 MiB by default),
/// tells what its sender answered, and then writes one that fits.
struct Oversizing {
    told: tokio::sync::mpsc::UnboundedSender<String>,
}

impl ostrel_contract_fixtures::example_contract::FeedHandler for Oversizing {
    async fn watch(
        &self,
        _ctx: ostrel_sdk::Ctx,
        _request: pb::CancelOrderRequest,
        out: ostrel_sdk::Sender<pb::OrderEvent>,
    ) -> Result<
        (),
        ostrel_sdk::HandlerError<ostrel_contract_fixtures::example_contract::FeedWatchError>,
    > {
        let big = pb::OrderEvent {
            order_id: "order".to_owned(),
            status: "x".repeat(1024 * 1024),
        };
        let refused = out.send(big).await;
        drop(self.told.send(format!("{refused:?}")));
        out.send(event("fits")).await?;
        Ok(())
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the handler of the trait is async and this one awaits nothing"
    )]
    async fn sync(
        &self,
        _ctx: ostrel_sdk::Ctx,
        _items: ostrel_sdk::Incoming<pb::OrderEvent>,
    ) -> Result<
        pb::Digest,
        ostrel_sdk::HandlerError<ostrel_contract_fixtures::example_contract::FeedSyncError>,
    > {
        Ok(pb::Digest { events: 0 })
    }

    #[expect(
        clippy::unused_async_trait_impl,
        reason = "the handler of the trait is async and this one awaits nothing"
    )]
    async fn chat(
        &self,
        _ctx: ostrel_sdk::Ctx,
        _items: ostrel_sdk::Incoming<pb::OrderEvent>,
        _out: ostrel_sdk::Sender<pb::OrderEvent>,
    ) -> Result<
        (),
        ostrel_sdk::HandlerError<ostrel_contract_fixtures::example_contract::FeedChatError>,
    > {
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rust_responder_is_refused_an_item_over_the_largest_the_op_allows_by_its_own_sdk_and_the_call_goes_on()
-> Test {
    use ostrel_contract_fixtures::example_contract::FeedHandler as _;
    let cluster = cluster_serving_contracts(2).await?;
    let serving_client = cluster.client(1).await?;
    let (told, mut hears) = tokio::sync::mpsc::unbounded_channel();
    let mut serving = serving_client
        .serve(Oversizing { told }.handlers()?)
        .only(&[Feed::WATCH])
        .group("feeders")
        .capacity(2)
        .drain_timeout(Duration::from_secs(3));
    let ready = serving.ready();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        drop(
            serving
                .run_until(async move {
                    drop(stopped.await);
                })
                .await,
        );
    });
    bounded("the responder being registered", GRACE, ready.wait()).await??;
    let caller = cluster.client(0).await?;

    let mut events = FeedClient::new(&caller).watch(watch("oversize")).await?;
    let mut statuses = Vec::new();
    while let Some(item) = next(&mut events).await? {
        statuses.push(item?.status);
    }

    assert_eq!(
        statuses,
        ["fits"],
        "the caller was sent the item that fits and the call ended well"
    );
    let answered = bounded("the sender's answer", GRACE, hears.recv())
        .await?
        .ok_or("the handler told nothing")?;
    assert!(
        answered.starts_with("Err(ItemTooLarge { size: ") && answered.contains("limit: 1048576"),
        "the sender refused the item before it was written: {answered}"
    );
    stop.send(()).map_err(|_gone| "the responder had stopped")?;
    bounded("the responder draining", GRACE, task).await??;
    Ok(())
}
