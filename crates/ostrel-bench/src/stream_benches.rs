//! The streaming benchmarks: the items a second of each pattern, the time of one item through a channel, and what
//! the node and its Backend hold of a stream whose consumer is slow.

use std::pin::Pin;
use std::time::{Duration, Instant};

use ostrel_bench::samples::{Row, summarize};
use ostrel_contract_fixtures::example_contract::{FeedClient, pb};
use ostrel_sdk::Stream;

use crate::rig::{BenchError, Rig};

/// The items of each pattern of the throughput rows.
const ITEMS: usize = 2_000;

/// The items of the channel row that has one item in flight.
const ROUND_TRIPS: usize = 500;

/// The items of the slow consumer, and how long it takes for each.
const SLOW_ITEMS: usize = 400;
const SLOW_PACE: Duration = Duration::from_millis(5);

/// The window of items the `Feed` ops of the example contract set.
const WINDOW_ITEMS: usize = 4;

fn event(text: &str) -> pb::OrderEvent {
    pb::OrderEvent {
        order_id: "order".to_owned(),
        status: text.to_owned(),
    }
}

fn watch(items: usize) -> pb::CancelOrderRequest {
    pb::CancelOrderRequest {
        order_id: items.to_string(),
    }
}

async fn next<S: Stream + Unpin>(stream: &mut S) -> Option<S::Item> {
    std::future::poll_fn(|cx| Pin::new(&mut *stream).poll_next(cx)).await
}

/// The items a second of the three patterns, each with the time between two items the receiving side read (or the
/// sending side wrote), and the time of one item through a channel with none other in flight.
pub(crate) async fn streams(rig: &Rig) -> Result<Vec<Row>, BenchError> {
    let feed = FeedClient::new(&rig.client);
    let mut warm = feed.watch(watch(10)).await?;
    while let Some(item) = next(&mut warm).await {
        item?;
    }

    let began = Instant::now();
    let mut events = feed.watch(watch(ITEMS)).await?;
    let mut gaps = Vec::with_capacity(ITEMS);
    let mut last = Instant::now();
    while let Some(item) = next(&mut events).await {
        item?;
        let now = Instant::now();
        gaps.push(now.duration_since(last));
        last = now;
    }
    let request_stream = summarize(
        "request-stream: time between two items read",
        &gaps,
        Some(began.elapsed()),
    )?;

    let began = Instant::now();
    let (mut tx, response) = feed.sync().open().await?;
    let mut sends = Vec::with_capacity(ITEMS);
    for _ in 0..ITEMS {
        let sending = Instant::now();
        tx.send(event("e")).await?;
        sends.push(sending.elapsed());
    }
    tx.close()?;
    let digest = response.await?;
    let took = began.elapsed();
    if usize::try_from(digest.events)? != ITEMS {
        return Err(format!("the response counted {} items of {ITEMS}", digest.events).into());
    }
    let stream_request = summarize("stream-request: time of one send", &sends, Some(took))?;

    let began = Instant::now();
    let (mut tx, mut answers) = feed.chat().open().await?;
    let sending = async {
        for _ in 0..ITEMS {
            tx.send(event("e")).await?;
        }
        tx.close()?;
        Ok::<(), BenchError>(())
    };
    let receiving = async {
        let mut gaps = Vec::with_capacity(ITEMS);
        let mut last = Instant::now();
        while let Some(answer) = next(&mut answers).await {
            answer?;
            let now = Instant::now();
            gaps.push(now.duration_since(last));
            last = now;
        }
        Ok::<Vec<Duration>, BenchError>(gaps)
    };
    let (sent, received) = tokio::join!(sending, receiving);
    sent?;
    let gaps = received?;
    let channel = summarize(
        "channel: time between two items read, both ways at once",
        &gaps,
        Some(began.elapsed()),
    )?;

    let (mut tx, mut answers) = feed.chat().open().await?;
    let mut trips = Vec::with_capacity(ROUND_TRIPS);
    for _ in 0..ROUND_TRIPS {
        let began = Instant::now();
        tx.send(event("one")).await?;
        next(&mut answers)
            .await
            .ok_or("the channel ended before it answered")??;
        trips.push(began.elapsed());
    }
    tx.close()?;
    while let Some(answer) = next(&mut answers).await {
        answer?;
    }
    let one_in_flight = summarize(
        "channel: one item sent and answered, 1 in flight",
        &trips,
        None,
    )?;

    Ok(vec![request_stream, stream_request, channel, one_in_flight])
}

/// A stream whose consumer takes [`SLOW_PACE`] for each of [`SLOW_ITEMS`] items against a Responder that writes as
/// fast as it is granted: what the Backend held of the stream at most, how far ahead of the reader the Responder
/// wrote at most, and what the node's resident memory did.
pub(crate) async fn slow_consumer(rig: &Rig, backend: &str) -> Result<String, BenchError> {
    let feed = FeedClient::new(&rig.client);
    let before = rig.node_resident_bytes()?;
    let mut events = feed.watch(watch(SLOW_ITEMS)).await?;
    let call_id = events.call_id().to_string();
    let mut received = 0_usize;
    let mut most_held: Option<u64> = None;
    let mut most_ahead: Option<usize> = None;
    while let Some(item) = next(&mut events).await {
        item?;
        received += 1;
        if let Some(held) = rig.stream_entries(&call_id, "down").await? {
            most_held = most_held.max(Some(held));
        }
        if let Some(written) = rig.call_field(&call_id, "s:down:last").await? {
            most_ahead = most_ahead.max(Some(written.parse::<usize>()?.saturating_sub(received)));
        }
        tokio::time::sleep(SLOW_PACE).await;
    }
    let after = rig.node_resident_bytes()?;
    if received != SLOW_ITEMS {
        return Err(format!("the consumer read {received} of {SLOW_ITEMS} items").into());
    }
    let held = most_held.map_or_else(
        || "not counted (it is inside the node)".to_owned(),
        |held| format!("at most {held} entries"),
    );
    let ahead = most_ahead.map_or_else(
        || "not counted".to_owned(),
        |ahead| format!("at most {ahead} items"),
    );
    Ok(format!(
        "[{backend}] slow consumer, {SLOW_ITEMS} items one every {SLOW_PACE:?}: the Backend held {held}; the Responder's lead over the reader {ahead} (window {WINDOW_ITEMS}); node resident memory {before} bytes before, {after} after"
    ))
}
