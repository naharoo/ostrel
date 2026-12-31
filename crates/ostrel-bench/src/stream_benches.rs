//! The streaming benchmarks: the items a second of each pattern, the time of one item through a channel, and what
//! the node and its Backend hold of a stream whose consumer is slow.

use std::pin::Pin;
use std::time::{Duration, Instant};

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ostrel_bench::samples::{Row, summarize};
use ostrel_contract_fixtures::example_contract::{FeedClient, pb};
use ostrel_e2e::wait::{GRACE, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::{Client, Stream};
use tokio::task::JoinHandle;

use crate::benches::{issue_call, timed};
use crate::rig::{Backend, BenchError, NodeProcess, Rig};

/// The items of each pattern of the throughput rows.
const ITEMS: usize = 2_000;

/// The items of the channel row that has one item in flight.
const ROUND_TRIPS: usize = 500;

/// The items of the slow consumer, and how long it takes for each.
const SLOW_ITEMS: usize = 400;
const SLOW_PACE: Duration = Duration::from_millis(5);

/// The calls and the round trips each row of `slow-backend` times.
const BEHIND_SAMPLES: usize = 50;

/// The round trips one channel carries before the next opens: a channel call ends at the deadline of its op, which
/// the trips of a slow Backend (about 0.65 s each at 5 ms on Postgres) would outlast if one channel carried them all.
const MAX_TRIPS_PER_CHANNEL: usize = 10;

/// The streams that are saturated beside the calls of a row: one, and as many as hold the slots of a Session and
/// leave frames parked behind them.
const SATURATED_STREAMS: [usize; 2] = [1, 8];

/// The items a saturated stream asks for, more than any row reads before it ends the stream.
const FLOOD_ITEMS: usize = 10_000_000;

/// The items every stream of a flood has delivered before a row is timed.
const FLOODING_AFTER: usize = 10;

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
pub(crate) async fn streams(rig: &impl Rig) -> Result<Vec<Row>, BenchError> {
    let feed = FeedClient::new(rig.client());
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
pub(crate) async fn slow_consumer(rig: &impl Rig, backend: Backend) -> Result<String, BenchError> {
    let feed = FeedClient::new(rig.client());
    let process = rig.process()?;
    let before = process.map(NodeProcess::resident_bytes).transpose()?;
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
    let after = process.map(NodeProcess::resident_bytes).transpose()?;
    if received != SLOW_ITEMS {
        return Err(format!("the consumer read {received} of {SLOW_ITEMS} items").into());
    }
    let held = most_held.map_or_else(
        || entries_not_counted(backend).to_owned(),
        |held| format!("at most {held} entries"),
    );
    let ahead = most_ahead.map_or_else(
        || "not counted".to_owned(),
        |ahead| format!("at most {ahead} items"),
    );
    let resident = match (before, after) {
        (Some(before), Some(after)) => format!("{before} bytes before, {after} after"),
        _not_read => "not read (the rig has no process of the node to read)".to_owned(),
    };
    Ok(format!(
        "[{}] slow consumer, {SLOW_ITEMS} items one every {SLOW_PACE:?}: the Backend held {held}; the Responder's lead over the reader {ahead} (window {WINDOW_ITEMS}); node resident memory {resident}",
        backend.name()
    ))
}

/// Why the rig did not count the entries a stream holds in `backend`.
fn entries_not_counted(backend: Backend) -> &'static str {
    match backend {
        Backend::Memory => "not counted (the memory Backend is inside the node)",
        Backend::Postgres(_) => {
            "not counted (the entries are rows in the Backend, and the rig has no reader for them)"
        }
        Backend::Redis => "not counted",
    }
}

/// Streams of `Watch` whose reader never waits, so that their Responder writes as fast as the credit it is given allows
/// and the Session's slots for stream steps are taken for as long as the flood lasts.
struct Flood {
    readers: Vec<JoinHandle<()>>,
    delivered: Vec<Arc<AtomicUsize>>,
}

impl Flood {
    async fn start(client: &Client, streams: usize) -> Result<Self, BenchError> {
        let feed = FeedClient::new(client);
        let mut readers = Vec::with_capacity(streams);
        let mut delivered = Vec::with_capacity(streams);
        for _stream in 0..streams {
            let mut events = feed.watch(watch(FLOOD_ITEMS)).await?;
            let count = Arc::new(AtomicUsize::new(0));
            let counting = Arc::clone(&count);
            readers.push(tokio::spawn(async move {
                while let Some(Ok(_item)) = next(&mut events).await {
                    counting.fetch_add(1, Ordering::SeqCst);
                }
            }));
            delivered.push(count);
        }
        let flood = Self { readers, delivered };
        flood.until_flowing().await?;
        Ok(flood)
    }

    async fn until_flowing(&self) -> Result<(), BenchError> {
        until(
            "every stream of the flood delivering",
            GRACE * 30,
            || async {
                self.delivered
                    .iter()
                    .all(|count| count.load(Ordering::SeqCst) >= FLOODING_AFTER)
                    .then_some(())
            },
        )
        .await
        .map_err(|stalled| format!("{} within {:?}", stalled.what, stalled.within))?;
        Ok(())
    }

    /// The items the streams delivered in all, so far.
    fn items(&self) -> usize {
        self.delivered
            .iter()
            .map(|count| count.load(Ordering::SeqCst))
            .sum()
    }

    /// Ends the streams.
    fn end(self) {
        for reader in self.readers {
            reader.abort();
        }
    }
}

async fn unary_calls(client: &Client, label: &str) -> Result<Vec<Duration>, BenchError> {
    let mut took = Vec::with_capacity(BEHIND_SAMPLES);
    for call in 0..BEHIND_SAMPLES {
        let order = Behaviour::Answer.order_id(&format!("{label}-{call}"));
        took.push(timed(client, issue_call(&order)?).await?);
    }
    Ok(took)
}

fn trips_per_channel() -> Vec<usize> {
    let mut left = BEHIND_SAMPLES;
    let mut per_channel = Vec::new();
    while left > 0 {
        let trips = left.min(MAX_TRIPS_PER_CHANNEL);
        per_channel.push(trips);
        left -= trips;
    }
    per_channel
}

async fn round_trips(client: &Client) -> Result<Vec<Duration>, BenchError> {
    let feed = FeedClient::new(client);
    let mut trips = Vec::with_capacity(BEHIND_SAMPLES);
    for on_this_channel in trips_per_channel() {
        let (mut tx, mut answers) = feed.chat().open().await?;
        for _trip in 0..on_this_channel {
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
    }
    Ok(trips)
}

/// What a result and a channel's answer wait behind: a unary call and a one-item channel round trip at one in flight,
/// timed with nothing beside them and then beside one and beside eight streams a Responder writes as fast as it is
/// granted, on the Session the call's result and the channel's frames share. The rows differ from the first of each
/// kind by what the saturated streams cost the frames behind them, which a slow Backend (`--backend-latency-ms`)
/// stretches.
pub(crate) async fn behind_saturated_streams(rig: &impl Rig) -> Result<Vec<Row>, BenchError> {
    for call in 0..BEHIND_SAMPLES / 4 {
        let order = Behaviour::Answer.order_id(&format!("warm-{call}"));
        timed(rig.client(), issue_call(&order)?).await?;
    }
    let mut rows = vec![
        summarize(
            "unary call, no stream beside it",
            &unary_calls(rig.client(), "quiet").await?,
            None,
        )?,
        summarize(
            "channel round trip, no stream beside it",
            &round_trips(rig.client()).await?,
            None,
        )?,
    ];
    for streams in SATURATED_STREAMS {
        let flood = Flood::start(rig.client(), streams).await?;
        let items_before = flood.items();
        let began = Instant::now();
        let calls = unary_calls(rig.client(), "busy").await?;
        let trips = round_trips(rig.client()).await?;
        let delivered = flood.items() - items_before;
        let flooding_for = began.elapsed();
        flood.end();
        writeln_flood(streams, delivered, flooding_for)?;
        rows.push(summarize(
            &format!("unary call, beside {streams} saturated stream(s)"),
            &calls,
            None,
        )?);
        rows.push(summarize(
            &format!("channel round trip, beside {streams} saturated stream(s)"),
            &trips,
            None,
        )?);
    }
    Ok(rows)
}

fn writeln_flood(streams: usize, delivered: usize, over: Duration) -> Result<(), BenchError> {
    use std::io::Write as _;
    writeln!(
        std::io::stdout(),
        "{streams} saturated stream(s) delivered {delivered} items in {over:?} while the rows beside them were timed"
    )?;
    Ok(())
}

#[cfg(test)]
#[path = "stream_benches_test.rs"]
mod stream_benches_test;
