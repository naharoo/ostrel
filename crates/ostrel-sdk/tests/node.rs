//! The generated stubs of the example contract, through the sdk, against a node running in this process: a
//! test starts a node on a manual clock, pushes the contract, serves a handler and calls it.

use std::error::Error;
use std::future::{Future, IntoFuture};

use ostrel_sdk::{Ctx, HandlerError};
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
    let mut responder = Responder::start(
        client
            .serve(handlers)
            .only(&[Orders::CANCEL, Orders::MOVE])
            .group("warehouse")
            .capacity(1),
    );
    responder.until_ready().await?;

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
