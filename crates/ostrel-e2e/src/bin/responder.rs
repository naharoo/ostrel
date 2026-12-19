//! A responder that runs as a process of its own, so that a scenario can kill it.
//!
//! It serves the warehouse of the orders contract. It says what its handlers do on its standard output, one
//! `<event> <order_id>` line each, and releases a gate when a line `release <name>` arrives on its standard
//! input and moves its clock ahead by `<milliseconds>` when a line `advance <milliseconds>` does; it answers a line `fence <token>` with the same line on its standard output, so that a scenario knows
//! everything the handlers said before is in the output it collects. It drains and exits when it is sent `SIGTERM`.

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, SystemTime};

use ostrel_contract_fixtures::billing_contract::InvoicesHandler;
use ostrel_contract_fixtures::example_contract::{
    Feed, FeedChatError, FeedHandler, FeedSyncError, FeedWatchError, Notices, NoticesHandler,
    Orders, OrdersHandler, pb,
};
use ostrel_e2e::file_time::FileTime;
use ostrel_e2e::gates::Gates;
use ostrel_e2e::responder_args::{FollowedClock, ResponderArgs};
use ostrel_e2e::responder_process::{NOT_READY_PREFIX, READY_LINE};
use ostrel_e2e::shared_clock::{FileClock, serve_probe};
use ostrel_e2e::warehouse::Warehouse;
use ostrel_sdk::{Client, Config, Credentials, Endpoint, Serve, Time};
use ostrel_sdk::{Ctx, Incoming, Sender};
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::signal::unix::{SignalKind, signal};

fn main() -> ExitCode {
    let (args, manual_clock) = match ResponderArgs::parse_following(std::env::args().skip(1)) {
        Ok(parsed) => parsed,
        Err(unusable) => return failed(&unusable),
    };
    log_to_stderr_at_the_level_named_by_the_environment();
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(unbuildable) => return failed(&unbuildable),
    };
    let ended = runtime.block_on(run(args, manual_clock));
    // A task waiting on standard input would hold a shutdown that waits for it, and a test that has not closed
    // the input would wait for a process that has nothing left to do.
    runtime.shutdown_background();
    match ended {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => failed(&failure),
    }
}

/// Writes the tracing events of the SDK and of the transport under it to standard error at the level that
/// `OSTREL_E2E_LOG` names (`error` to `trace`); with the variable unset or not a level, nothing is written.
fn log_to_stderr_at_the_level_named_by_the_environment() {
    let Some(level) = std::env::var("OSTREL_E2E_LOG").ok().and_then(|named| {
        named
            .parse::<tracing_subscriber::filter::LevelFilter>()
            .ok()
    }) else {
        return;
    };
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_writer(std::io::stderr)
        .init();
}

async fn run(
    args: ResponderArgs,
    manual_clock: Option<FollowedClock>,
) -> Result<(), Box<dyn std::error::Error>> {
    let ahead = Arc::new(AtomicI64::new(args.clock_ahead_ms));
    let client = connected(&args, manual_clock.as_ref(), &ahead).await?;
    let gates = Gates::default();
    let warehouse = warehouse_in(&args.group, &gates, args.second_group.is_some());
    tokio::spawn(reading_commands(gates.clone(), ahead));
    let mut terminated = signal(SignalKind::terminate())?;
    let drain_timeout = Duration::from_millis(args.drain_timeout_ms);
    let mut orders = OrdersHandler::handlers(warehouse.clone())?;
    let mut served = vec![
        Orders::AMEND,
        Orders::CANCEL,
        Orders::CREATE,
        Orders::MOVE,
        Orders::RESERVE,
        Orders::RESTOCK,
        Orders::TRACK,
    ];
    if args.notices {
        orders = orders.and(NoticesHandler::handlers(warehouse.clone())?)?;
        served.extend([Notices::ANNOUNCE, Notices::CONFIRM]);
    }
    if args.feed {
        orders = orders.and(Feeder.handlers()?)?;
        served.extend([Feed::CHAT, Feed::SYNC, Feed::WATCH]);
    }
    let serving = client
        .serve(orders)
        .only(&served)
        .group(&args.group)
        .capacity(args.capacity)
        .drain_timeout(drain_timeout);
    let serving = labelled_by_instance(serving, args.instance_label.as_ref());
    let serving = serving
        .and_serve(InvoicesHandler::handlers(warehouse.clone())?)
        .group(&args.group)
        .capacity(args.capacity)
        .drain_timeout(drain_timeout);
    let serving = if args.shipping {
        let shipping = serving
            .and_serve(warehouse.shipping_handlers()?)
            .group(&args.group)
            .capacity(args.capacity)
            .drain_timeout(drain_timeout);
        labelled_by_instance(
            labelled_by_group(shipping, args.group_label_key.as_deref(), &args.group),
            args.instance_label.as_ref(),
        )
    } else {
        serving
    };
    let serving = match &args.second_group {
        Some(second_group) => labelled_by_group(
            serving
                .and_serve(warehouse_in(second_group, &gates, true).shipping_handlers()?)
                .group(second_group)
                .capacity(args.capacity)
                .drain_timeout(drain_timeout),
            args.group_label_key.as_deref(),
            second_group,
        ),
        None => serving,
    };
    let serving = if args.broadcast {
        serving
            .and_serve(warehouse.broadcast_handlers()?)
            .group(&args.group)
            .capacity(args.capacity)
            .drain_timeout(drain_timeout)
    } else {
        serving
    };
    let mut serving = serving;
    let ready = serving.ready();
    let announcing = tokio::spawn(async move {
        match ready.wait().await {
            Ok(()) => say(READY_LINE),
            Err(not_ready) => say(&format!("{NOT_READY_PREFIX}{not_ready}")),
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

/// The handlers of the `Feed` ops, scripted by the request: `watch` writes as many items as its `order_id`
/// says and ends, or when it says `forever` waits for its call to be stopped and says why it was.
struct Feeder;

fn event(text: &str) -> pb::OrderEvent {
    pb::OrderEvent {
        order_id: "order".to_owned(),
        status: text.to_owned(),
    }
}

/// The word a stop is reported by.
fn why(stopped: &ostrel_sdk::Cancelled) -> &'static str {
    match stopped {
        ostrel_sdk::Cancelled::Requested { .. } => "requested",
        ostrel_sdk::Cancelled::SessionLost => "session-lost",
        ostrel_sdk::Cancelled::StreamEnded { .. } => "stream-ended",
        ostrel_sdk::Cancelled::DeadlinePassed => "deadline",
        ostrel_sdk::Cancelled::Gone => "gone",
        ostrel_sdk::Cancelled::DrainTimeout => "drain-timeout",
        _other => "other",
    }
}

impl FeedHandler for Feeder {
    async fn watch(
        &self,
        ctx: Ctx,
        request: pb::CancelOrderRequest,
        out: Sender<pb::OrderEvent>,
    ) -> Result<(), ostrel_sdk::HandlerError<FeedWatchError>> {
        say(&format!("started {}", request.order_id));
        if request.order_id == "forever" {
            let stopped = ctx.cancelled().await;
            say(&format!("stopped {}", why(&stopped)));
            return Err(ctx.cancelled_error());
        }
        let count: usize = request
            .order_id
            .parse()
            .map_err(ostrel_sdk::HandlerError::undeclared)?;
        for number in 0..count {
            out.send(event(&number.to_string())).await?;
        }
        Ok(())
    }

    async fn sync(
        &self,
        _ctx: Ctx,
        mut items: Incoming<pb::OrderEvent>,
    ) -> Result<pb::Digest, ostrel_sdk::HandlerError<FeedSyncError>> {
        let mut events = 0;
        while let Some(item) = items.next().await {
            item?;
            events += 1;
        }
        Ok(pb::Digest { events })
    }

    async fn chat(
        &self,
        ctx: Ctx,
        mut items: Incoming<pb::OrderEvent>,
        out: Sender<pb::OrderEvent>,
    ) -> Result<(), ostrel_sdk::HandlerError<FeedChatError>> {
        say("chatting");
        loop {
            tokio::select! {
                biased;
                stopped = ctx.cancelled() => {
                    say(&format!("stopped {}", why(&stopped)));
                    return Err(ctx.cancelled_error());
                }
                item = items.next() => match item {
                    Some(item) => out.send(event(&item?.status.to_uppercase())).await?,
                    None => return Ok(()),
                },
            }
        }
    }
}

/// The client of the responder: on the manual clock it follows, or on the runtime's clock skewed by `ahead`.
async fn connected(
    args: &ResponderArgs,
    manual_clock: Option<&FollowedClock>,
    ahead: &Arc<AtomicI64>,
) -> Result<Client, Box<dyn std::error::Error>> {
    let endpoint: Endpoint = args.endpoint.parse()?;
    let token_endpoint = match &args.token_endpoint {
        Some(token_endpoint) => token_endpoint.parse()?,
        None => endpoint.serving_tokens(),
    };
    let clock = Arc::clone(ahead);
    let config = Config::new(
        endpoint,
        Credentials::ClientSecret {
            client_id: args.client_id.parse()?,
            secret: args.secret.clone().try_into()?,
        },
    )
    .with_token_endpoint(token_endpoint);
    let time = match manual_clock {
        Some(manual) => following(manual)?,
        None => Time::runtime()
            .with_wall(move || skewed(SystemTime::now(), clock.load(Ordering::SeqCst))),
    };
    Ok(Client::connect_with_time(&config, time).await?)
}

/// The time of the cluster's manual clock, which the process follows as a node does: it serves the probe a scenario
/// asks for the loops its timers are asleep in and tells of every move.
fn following(manual: &FollowedClock) -> Result<Time, Box<dyn std::error::Error>> {
    let path = std::path::PathBuf::from(&manual.file);
    let clock = Arc::new(FileClock::new(path.clone())?);
    let served = serve_probe(
        path,
        &manual.token,
        Arc::clone(&clock),
        Arc::new(|| {}),
        Arc::new(|| {}),
    )?;
    // Leaked, not dropped: the probe answers until the process is gone.
    Box::leak(Box::new(served));
    Ok(Time::new(FileTime::new(clock)))
}

/// The registration just declared, labelled with the name of its group under `key` when the scenario asks for it.
fn labelled_by_instance(serving: Serve, label: Option<&(String, String)>) -> Serve {
    match label {
        Some((name, value)) => serving.label(name, value),
        None => serving,
    }
}

fn labelled_by_group(serving: Serve, key: Option<&str>, group: &str) -> Serve {
    match key {
        Some(key) => serving.label(key, group),
        None => serving,
    }
}

/// The warehouse of the registration in `group`, whose reports name the group when the responder has two.
fn warehouse_in(group: &str, gates: &Gates, names_group: bool) -> Warehouse {
    let group_named = group.to_owned();
    Warehouse {
        group: group.to_owned(),
        gates: gates.clone(),
        report: Arc::new(move |event, order_id| {
            if names_group {
                say(&format!("{event} {order_id} @{group_named}"));
            } else {
                say(&format!("{event} {order_id}"));
            }
        }),
    }
}

/// `now` moved `skew_ms` milliseconds ahead, or behind when negative.
fn skewed(now: SystemTime, skew_ms: i64) -> SystemTime {
    let by = Duration::from_millis(skew_ms.unsigned_abs());
    if skew_ms < 0 { now - by } else { now + by }
}

async fn reading_commands(gates: Gates, ahead: Arc<AtomicI64>) {
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if let Some(name) = line.strip_prefix("release ") {
            gates.release(name);
        } else if let Some(milliseconds) = line
            .strip_prefix("advance ")
            .and_then(|milliseconds| milliseconds.parse::<i64>().ok())
        {
            ahead.fetch_add(milliseconds, Ordering::SeqCst);
        } else if line.starts_with("fence ") {
            say(&line);
        }
    }
}

#[expect(
    clippy::print_stdout,
    reason = "the test that started this process reads what the handlers do from its standard output"
)]
fn say(line: &str) {
    println!("{line}");
}

#[expect(
    clippy::print_stderr,
    reason = "the process says why it ended on the one stream a test collects for that"
)]
fn failed(why: &dyn std::fmt::Display) -> ExitCode {
    eprintln!("{why}");
    ExitCode::FAILURE
}
