//! The generated stubs of the example contract, through the sdk, against a node running in this process: a
//! test starts a node on a manual clock, pushes the contract, serves a handler and calls it.

use std::error::Error;
use std::future::{Future, IntoFuture};
use std::time::Duration;

use ostrel_sdk::{CallError, Ctx, HandlerError, OutcomeCode};
use ostrel_testkit::call_log::CallLog;
use ostrel_testkit::example_contract::{
    DESCRIPTOR_SET, Orders, OrdersAmendError, OrdersCancelError, OrdersClient, OrdersCreateError,
    OrdersHandler, OrdersMoveError, OrdersReserveError, OrdersRestockError, OrdersTrackError,
    PACKAGE, pb,
};
use ostrel_testkit::node::{Node, Responder};
use ostrel_testkit::stall::{PATIENCE, within};

struct Warehouse(CallLog<String>);

impl OrdersHandler for Warehouse {
    fn create(
        &self,
        _ctx: Ctx,
        request: pb::CreateOrderRequest,
    ) -> impl Future<Output = Result<pb::CreateOrderResponse, HandlerError<OrdersCreateError>>> + Send
    {
        std::future::ready(Ok(pb::CreateOrderResponse {
            order_id: request.order_id,
        }))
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
        request: pb::CancelOrderRequest,
    ) -> impl Future<Output = Result<pb::Acknowledgement, HandlerError<OrdersMoveError>>> + Send
    {
        self.0.record(request.order_id);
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

#[tokio::test(flavor = "multi_thread")]
async fn a_generated_call_reaches_the_handler_served_on_a_node_with_a_manual_clock()
-> Result<(), Box<dyn Error>> {
    let (node, _clock) = Node::start_with_manual_clock().await?;
    node.push(PACKAGE, DESCRIPTOR_SET).await?;
    let client = node.client().await?;
    let calls = CallLog::new();
    let handlers = Warehouse(calls.clone()).handlers()?;
    let responder = Responder::start(
        client
            .serve(handlers)
            .only(&[Orders::CANCEL, Orders::MOVE])
            .group("warehouse")
            .capacity(1),
    );
    within("the responder serving", PATIENCE, until_served(&client)).await??;

    let request = pb::CancelOrderRequest {
        order_id: "o-1".to_owned(),
    };
    let answered = within(
        "the call",
        PATIENCE,
        OrdersClient::new(&client).r#move(request).into_future(),
    )
    .await?;

    assert_eq!(answered?, pb::Acknowledgement {});
    assert_eq!(calls.recorded(), ["o-1"]);
    responder.stop().await?;
    node.shutdown().await?;
    Ok(())
}

/// Asks the op the responder serves besides the one under test until it is answered, since a node dispatches a
/// call at once and refuses it when no responder has registered yet.
#[expect(
    deprecated,
    reason = "Cancel is the only op of the example contract that takes no idempotency key and is not the one under test"
)]
async fn until_served(client: &ostrel_sdk::Client) -> Result<(), Box<dyn Error>> {
    let deadline = tokio::time::Instant::now() + PATIENCE;
    loop {
        let probe = OrdersClient::new(client)
            .cancel(pb::CancelOrderRequest {
                order_id: "probe".to_owned(),
            })
            .into_future()
            .await;
        match probe {
            Ok(_) => return Ok(()),
            Err(CallError::Ostrel(failure)) if failure.code() == OutcomeCode::NoResponders => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(format!(
                        "no responder was served within {PATIENCE:?}, the last answer was {failure:?}"
                    )
                    .into());
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(other) => return Err(other.into()),
        }
    }
}
