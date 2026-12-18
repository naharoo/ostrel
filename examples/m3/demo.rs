//! The third milestone, end to end: a stream whose consumer is slower than its producer is held to its window by
//! credits, and a stream whose Responder's node is killed ends `STREAM_INTERRUPTED`.
//!
//! Run it with `just demo`, which runs it after the second milestone's demo. It starts a Redis container and two
//! `ostrel serve` processes on real time, a Responder of the `Feed` ops on the second node and a caller on the
//! first, then:
//!
//! 1. calls `Feed/Watch` for two hundred events and reads them a hundred milliseconds apart. The Responder
//!    writes faster than that, so its `send` waits for credit, which the caller grants as it consumes: the demo
//!    prints how far ahead of the reader the Responder has written, which never passes the window of four;
//! 2. calls `Feed/Watch` that never ends, kills the second node, and waits for the lease of the node: the caller
//!    is told `STREAM_INTERRUPTED` and the handler of the Responder is told its Session was lost.

use std::error::Error;
use std::path::Path;
use std::pin::Pin;
use std::time::Duration;

use ostrel_contract_fixtures::billing_contract;
use ostrel_contract_fixtures::example_contract::{self, FeedClient, pb};
use ostrel_core::node_lease::LEASE_TTL;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_sdk::{CallError, Stream};

const CALL_TIMEOUT: Duration = Duration::from_secs(120);

/// How long a node lets an attempt that was told to stop run on before it counts as gone.
const STOP_GRACE: Duration = Duration::from_secs(3);

/// How long the consumer of the first story takes for each event.
const CONSUMER_PACE: Duration = Duration::from_millis(100);

/// How many events a Responder may write ahead of the consumer: the window of an op.
const WINDOW: usize = 4;

const EVENTS: usize = 200;

/// How often the first story says how many events the Backend holds.
const REPORT_EVERY: usize = 20;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut cluster = started_cluster().await?;
    let caller = cluster.client(0).await?;
    say("starting a Responder of the Feed ops on node 1");
    let mut responder = cluster.feed_responder(1, "feeders", 4)?;
    responder.until_ready(GRACE).await?;
    cluster.until_serving(&caller).await?;

    held_to_its_window(&cluster, &caller).await?;
    interrupted_by_a_killed_node(&mut cluster, &caller, &mut responder).await?;
    Ok(())
}

fn watch(events: &str) -> pb::CancelOrderRequest {
    pb::CancelOrderRequest {
        order_id: events.to_owned(),
    }
}

async fn next<S: Stream + Unpin>(
    stream: &mut S,
) -> Result<Option<S::Item>, ostrel_e2e::wait::Stalled> {
    bounded(
        "the next event",
        GRACE,
        std::future::poll_fn(|cx| Pin::new(&mut *stream).poll_next(cx)),
    )
    .await
}

async fn held_to_its_window(
    cluster: &Cluster,
    caller: &ostrel_sdk::Client,
) -> Result<(), Box<dyn Error>> {
    say(&format!(
        "calling Feed/Watch for {EVENTS} events, reading one every {CONSUMER_PACE:?}: the window is {WINDOW}"
    ));
    let mut events = FeedClient::new(caller)
        .watch(watch(&EVENTS.to_string()))
        .await?;
    let call_id = events.call_id().to_string();
    let mut received = 0;
    let mut most_ahead = 0;
    while let Some(event) = next(&mut events).await? {
        let event = event?;
        received += 1;
        let written: usize = cluster
            .redis
            .call_field(&call_id, "s:down:last")
            .await?
            .parse()?;
        let ahead = written.saturating_sub(received);
        most_ahead = most_ahead.max(ahead);
        if received % REPORT_EVERY == 0 {
            say(&format!(
                "  read event {} ({received} of {EVENTS}); the Responder has written {written}, {ahead} ahead of the reader",
                event.status
            ));
        }
        tokio::time::sleep(CONSUMER_PACE).await;
    }
    say(&format!(
        "  all {received} events read; the Responder was never more than {most_ahead} ahead of the reader, and the window is {WINDOW}"
    ));
    if received != EVENTS || most_ahead > WINDOW {
        return Err("the stream was not held to its window".into());
    }
    Ok(())
}

async fn interrupted_by_a_killed_node(
    cluster: &mut Cluster,
    caller: &ostrel_sdk::Client,
    responder: &mut ostrel_e2e::responder_process::ResponderProcess,
) -> Result<(), Box<dyn Error>> {
    say("calling Feed/Watch for a stream that never ends");
    let mut events = FeedClient::new(caller).watch(watch("forever")).await?;
    responder
        .event("the handler starting", "started forever", GRACE)
        .await?;
    say("killing node 1, which carries the Responder of the stream");
    cluster
        .nodes
        .get_mut(1)
        .ok_or("the cluster has no second node")?
        .kill()
        .await?;
    let bound = LEASE_TTL + cluster.timing().reaper_interval + STOP_GRACE + GRACE;
    say(&format!(
        "waiting for the lease of the node ({LEASE_TTL:?}) and the stop grace ({STOP_GRACE:?}) to run out"
    ));
    let ended = bounded(
        "the stream ending",
        bound,
        std::future::poll_fn(|cx| Pin::new(&mut events).poll_next(cx)),
    )
    .await?;
    match ended {
        Some(Err(CallError::Ostrel(failure))) => {
            say(&format!("  the caller was told {:?}", failure.code()));
        }
        other => return Err(format!("the stream ended {other:?}").into()),
    }
    responder
        .event(
            "the handler told its Session was lost",
            "stopped session-lost",
            GRACE,
        )
        .await?;
    say("  the handler of the Responder was told its Session was lost");
    Ok(())
}

async fn started_cluster() -> Result<Cluster, Box<dyn Error>> {
    let target = std::env::current_exe()?
        .parent()
        .and_then(Path::parent)
        .ok_or("the demo does not run from a target directory")?
        .to_path_buf();
    say("starting Redis and two nodes");
    let mut options = ClusterOptions::new(
        path_text(&target.join("ostrel-e2e-node"))?,
        path_text(&target.join("ostrel-e2e-responder"))?,
        2,
    );
    options.extra = Extra {
        options: ConfigOptions {
            op_timeout: Some(CALL_TIMEOUT),
            ..ConfigOptions::default()
        },
        ..Extra::default()
    };
    options.timing = Timing {
        stop_grace: Some(STOP_GRACE),
        ..Timing::default()
    };
    let cluster = Cluster::start(options).await?;
    say("pushing the orders and billing contracts through node 0");
    for (package, descriptor_set) in [
        (example_contract::PACKAGE, example_contract::DESCRIPTOR_SET),
        ("acme.billing.v1", billing_contract::DESCRIPTOR_SET),
    ] {
        let pushed = cluster.push_everywhere(0, package, descriptor_set).await?;
        say(&format!(
            "  {package}: HTTP {} {}",
            pushed.status, pushed.body
        ));
    }
    Ok(cluster)
}

fn path_text(path: &Path) -> Result<&str, Box<dyn Error>> {
    path.to_str().ok_or_else(|| "a path is not text".into())
}

#[expect(
    clippy::print_stdout,
    reason = "the demo tells its story on standard output"
)]
fn say(line: &str) {
    println!("{line}");
}
