//! The caller fixture of the Rust SDK in the cross-language matrix: one exchange per run, its transcript on
//! standard output.
//!
//! `--endpoint <url> --client-id <id> --secret <secret> --exchange <name>`.

use std::pin::Pin;
use std::process::ExitCode;
use std::time::Duration;

use ostrel_contract_fixtures::example_contract::{FeedClient, NoticesClient, OrdersClient, pb};
use ostrel_e2e::polyglot::exchange::{
    ANNOUNCED, CHATTED, Exchange, ORDER_ID, QUANTITY, SENT_ITEMS, SKU, WATCHED_ITEMS,
};
use ostrel_e2e::polyglot::expectations::FAILED_PREFIX;
use ostrel_e2e::polyglot::fixture_args::CallerFixtureArgs;
use ostrel_e2e::polyglot::refusal::{said_of, said_of_call};
use ostrel_sdk::{Client, Config, Credentials, Endpoint, Stream};

/// The timeout of every call of the matrix: out of reach of the matrix's own bound, so that a cell fails by
/// its transcript or by the bound of the run, never by a deadline this fixture chose.
const CALL_TIMEOUT: Duration = Duration::from_secs(600);

fn main() -> ExitCode {
    let args = match CallerFixtureArgs::parse(std::env::args().skip(1)) {
        Ok(parsed) => parsed,
        Err(unusable) => return refused(&unusable),
    };
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(unbuildable) => return refused(&unbuildable),
    };
    match runtime.block_on(run(args)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(failure) => failed(&*failure),
    }
}

async fn run(args: CallerFixtureArgs) -> Result<(), Box<dyn std::error::Error>> {
    let endpoint: Endpoint = args.endpoint.parse()?;
    let client = Client::connect(&Config::new(
        endpoint,
        Credentials::ClientSecret {
            client_id: args.client_id.parse()?,
            secret: args.secret.try_into()?,
        },
    ))
    .await?;
    match args.exchange {
        Exchange::RequestResponse => request_response(&client).await,
        Exchange::RequestStream => request_stream(&client).await,
        Exchange::StreamRequest => stream_request(&client).await,
        Exchange::Channel => channel(&client).await,
        Exchange::Broadcast => broadcast(&client).await,
    }
}

async fn request_response(client: &Client) -> Result<(), Box<dyn std::error::Error>> {
    let answered = OrdersClient::new(client)
        .create(pb::CreateOrderRequest {
            order_id: ORDER_ID.to_owned(),
            sku: SKU.to_owned(),
            quantity: QUANTITY,
        })
        .timeout(CALL_TIMEOUT)
        .await
        .map_err(|failure| said_of_call(&failure))?;
    say(&format!("response {}", answered.order_id));
    Ok(())
}

async fn request_stream(client: &Client) -> Result<(), Box<dyn std::error::Error>> {
    let mut events = FeedClient::new(client)
        .watch(pb::CancelOrderRequest {
            order_id: WATCHED_ITEMS.to_string(),
        })
        .timeout(CALL_TIMEOUT)
        .await
        .map_err(|failure| said_of_call(&failure))?;
    while let Some(item) = next_of(&mut events).await {
        let item = item.map_err(|failure| format!("{failure:?}"))?;
        say(&format!("item {} {}", item.order_id, item.status));
    }
    say("end");
    Ok(())
}

async fn stream_request(client: &Client) -> Result<(), Box<dyn std::error::Error>> {
    let (mut items, digest) = FeedClient::new(client)
        .sync()
        .timeout(CALL_TIMEOUT)
        .open()
        .await
        .map_err(|failure| said_of_call(&failure))?;
    for number in 0..SENT_ITEMS {
        items.send(sent(&number.to_string())).await?;
    }
    items.close()?;
    let digest = digest.await.map_err(|failure| said_of_call(&failure))?;
    say(&format!("digest {}", digest.events));
    Ok(())
}

async fn channel(client: &Client) -> Result<(), Box<dyn std::error::Error>> {
    let (mut items, mut answers) = FeedClient::new(client)
        .chat()
        .timeout(CALL_TIMEOUT)
        .open()
        .await
        .map_err(|failure| said_of_call(&failure))?;
    for status in CHATTED {
        items.send(sent(status)).await?;
    }
    items.close()?;
    while let Some(answer) = next_of(&mut answers).await {
        let answer = answer.map_err(|failure| format!("{failure:?}"))?;
        say(&format!("item {} {}", answer.order_id, answer.status));
    }
    say("end");
    Ok(())
}

async fn broadcast(client: &Client) -> Result<(), Box<dyn std::error::Error>> {
    let mut branches = NoticesClient::new(client)
        .announce(pb::Total { value: ANNOUNCED })
        .timeout(CALL_TIMEOUT)
        .branches()
        .await
        .map_err(|failure| said_of_call(&failure))?;
    let mut answered = Vec::new();
    while let Some(branch) = next_of(&mut branches).await {
        let value = match branch.result() {
            Ok(answer) => answer.value,
            Err(failure) => {
                return Err(format!("the branch of {} failed: {failure:?}", branch.group()).into());
            }
        };
        answered.push((branch.group().to_owned(), value));
    }
    branches
        .collect()
        .await
        .map_err(|failure| format!("{failure:?}"))?;
    answered.sort();
    for (group, value) in answered {
        say(&format!("branch {group} {value}"));
    }
    say("end");
    Ok(())
}

fn sent(status: &str) -> pb::OrderEvent {
    pb::OrderEvent {
        order_id: "up".to_owned(),
        status: status.to_owned(),
    }
}

async fn next_of<S: Stream + Unpin>(stream: &mut S) -> Option<S::Item> {
    std::future::poll_fn(|context| Pin::new(&mut *stream).poll_next(context)).await
}

#[expect(
    clippy::print_stdout,
    reason = "the matrix reads the transcript of a caller from its standard output"
)]
fn say(line: &str) {
    println!("{line}");
}

#[expect(
    clippy::print_stderr,
    reason = "a fixture that has no transcript to print says why on the stream the matrix collects for that"
)]
fn refused(why: &dyn std::fmt::Display) -> ExitCode {
    eprintln!("{why}");
    ExitCode::FAILURE
}

/// A call that did not complete: the last line of the transcript is what the node said about it, so that a
/// cell of the window reads the same line whichever language the refused caller was written in.
fn failed(failure: &(dyn std::error::Error + 'static)) -> ExitCode {
    say(&format!("{FAILED_PREFIX}{}", said_of(failure)));
    ExitCode::FAILURE
}
