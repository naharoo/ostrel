//! The caller API of the spec, compiled so that it cannot drift from the sdk. The text between the markers
//! is the example the spec shows.

use std::error::Error;
use std::pin::Pin;
use std::time::Duration;

use ostrel_contract_fixtures::example_contract::{
    FeedClient, NoticesClient, OrdersClient, OrdersCreateAttachment, OrdersCreateError, pb,
};
use ostrel_sdk::Stream;
use ostrel_sdk::identifiers::CallId;
use ostrel_sdk::{CallError, Client, OutcomeCode};

#[expect(
    dead_code,
    reason = "the example is compiled to show the api and is not run"
)]
async fn caller(
    request: pb::CreateOrderRequest,
    order: pb::CreateOrderRequest,
    user_jwt: &str,
    call_id: CallId,
    watched: pb::CancelOrderRequest,
) -> Result<(), Box<dyn Error>> {
    // spec:begin
    let ostrel = Client::from_env().await?;
    let orders = OrdersClient::new(&ostrel); // infallible: the op ids and content hash are checked when the generated code is compiled, and the runtime range it declares when it is built

    // request-response
    let res: Result<pb::CreateOrderResponse, CallError<OrdersCreateError>> = orders
        .create(request)
        .on_behalf_of(user_jwt)
        .timeout(Duration::from_secs(10)) // tighten only
        .metadata("x-ostrel-meta-region", "eu")
        .await;
    match res {
        Ok(response) => tracing::info!("created {}", response.order_id),
        Err(CallError::App(declared)) => match declared.error() {
            // declared, typed: declared.message(), .is_retryable() and .executed() carry the rest
            OrdersCreateError::InsufficientStock(stock) => tracing::info!("short of {}", stock.sku),
            OrdersCreateError::OrderAlreadyExists(_) => tracing::info!("{}", declared.message()),
        },
        Err(CallError::Ostrel(failure)) => {
            if failure.code() == OutcomeCode::DeadlineExceeded {
                tracing::info!("too late: {:?}", failure.executed());
            } else {
                tracing::info!("ended {:?}", failure.code());
            }
        }
    }

    // long call with a handle
    let handle = orders.create(order).start().await?; // returns after Accepted
    tracing::info!("{}", handle.call_id());
    let ended = handle.result().await; // typed as the awaited call is; or handle.cancel("user aborted").await, handle.detach()
    tracing::info!("{ended:?}");
    match orders.attach_create(call_id).await? {
        OrdersCreateAttachment::Running(joined) => joined.detach().await, // leaves the call running
        OrdersCreateAttachment::Ended(ended) => tracing::info!("{ended:?}"),
    }

    // broadcast
    let notices = NoticesClient::new(&ostrel);
    let branches = notices.announce(pb::Total::default()).branches().await?; // Stream<Item = NoticesAnnounceBranch>, one as each ends
    tracing::info!("{}", branches.call_id());
    let all = notices.announce(pb::Total::default()).collect().await?; // NoticesAnnounceCollected: outcome() and branches(); the error of a call decided without a response keeps its branches
    tracing::info!("{} branches", all.branches().len());

    // progress of any call
    let res = orders
        .create(pb::CreateOrderRequest::default())
        .on_progress(|report| tracing::info!("{:?}", report.percent()))
        .await;
    tracing::info!("{}", res.is_ok());

    // request-stream: items arrive as the caller takes them, which is what grants the responder credit
    let feed = FeedClient::new(&ostrel);
    let mut events = feed.watch(watched).await?; // a Stream of Result<OrderEvent, CallError<_>>
    while let Some(event) = std::future::poll_fn(|cx| Pin::new(&mut events).poll_next(cx)).await {
        tracing::info!("{}", event?.status);
    }

    // stream-request: send awaits credit; close half-closes; the response comes once the responder completes
    let (mut tx, response) = feed.sync().open().await?;
    tx.send(pb::OrderEvent::default()).await?;
    tx.close()?;
    tracing::info!("{} events", response.await?.events);

    // channel: items both ways, the call ends when the responder completes
    let (mut tx, mut rx) = feed.chat().open().await?;
    tx.send(pb::OrderEvent::default()).await?;
    tx.close()?;
    while let Some(event) = std::future::poll_fn(|cx| Pin::new(&mut rx).poll_next(cx)).await {
        tracing::info!("{}", event?.status);
    }
    // spec:end
    Ok(())
}

fn main() {}
