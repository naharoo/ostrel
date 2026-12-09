//! The caller API of the spec, compiled so that it cannot drift from the sdk. The text between the markers
//! is the example the spec shows.

use std::error::Error;
use std::time::Duration;

use ostrel_sdk::identifiers::CallId;
use ostrel_sdk::{Attachment, Call, CallError, Client, OutcomeCode};
use ostrel_testkit::example_contract::{
    NoticesClient, Orders, OrdersClient, OrdersCreateError, pb,
};
use prost::Message as _;

#[expect(
    dead_code,
    reason = "the example is compiled to show the api and is not run"
)]
async fn caller(
    request: pb::CreateOrderRequest,
    move_request: pb::CancelOrderRequest,
    user_jwt: &str,
    call_id: CallId,
) -> Result<(), Box<dyn Error>> {
    // spec:begin
    let ostrel = Client::from_env().await?;
    let orders = OrdersClient::new(&ostrel); // infallible: the op ids and content hash are checked when the generated code is compiled, and the runtime range it declares when it is built

    // request-response
    let res: Result<pb::CreateOrderResponse, CallError<OrdersCreateError>> = orders
        .create(request)
        .on_behalf_of(user_jwt.parse()?)
        .timeout(Duration::from_secs(10).try_into()?) // tighten only
        .metadata("x-ostrel-meta-region".parse()?, "eu".to_owned())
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
    let op = Orders::MOVE.parse()?;
    if let Attachment::Running(handle) = ostrel
        .start(Call::of(op, move_request.encode_to_vec()))
        .await?
    {
        tracing::info!("{}", handle.call_id()); // start returns after Accepted
        handle.cancel("user aborted".to_owned().try_into()?).await?;
        let ended = handle.result().await; // how the call ended: Response, Declared or Failed
        tracing::info!("{ended:?}");
    }
    if let Attachment::Running(joined) = ostrel.attach(call_id, None).await? {
        joined.detach().await; // leaves the call running
    }

    // broadcast: the decided call with every branch; branches() hands them over as they end instead
    let notices = NoticesClient::new(&ostrel);
    match notices.announce(pb::Total::default()).collect().await {
        Ok(all) => tracing::info!("{} branches", all.branches().len()),
        Err(failed) => tracing::info!("{} branches before it failed", failed.branches().len()),
    }

    // progress of any call
    let res = orders
        .create(pb::CreateOrderRequest::default())
        .on_progress(|report| tracing::info!("{:?}", report.percent()))
        .await;
    tracing::info!("{}", res.is_ok());
    // spec:end
    Ok(())
}

fn main() {}
