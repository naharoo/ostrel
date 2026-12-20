use ostrel_gateway_proto::canonical_descriptor_set::{ContentHash, canonicalize};
use ostrel_gateway_proto::identifiers::OpId;
use ostrel_sdk::Declared;

use super::*;

#[test]
fn every_op_constant_of_the_contract_is_an_op_id() {
    for constant in [
        Orders::CREATE,
        Orders::CANCEL,
        Orders::RESERVE,
        Orders::TRACK,
        Orders::MOVE,
        Quotes::CREATE,
        Quotes::PRICE,
    ] {
        assert!(
            constant.parse::<OpId>().is_ok(),
            "`{constant}` is no op id: {:?}",
            constant.parse::<OpId>()
        );
    }
}

#[test]
fn the_embedded_descriptor_set_hashes_to_the_embedded_content_hash() {
    let canonical = canonicalize(DESCRIPTOR_SET).expect("the embedded set is canonical");

    assert_eq!(canonical.as_bytes(), DESCRIPTOR_SET);
    assert_eq!(
        canonical.content_hash(),
        &CONTENT_HASH
            .parse::<ContentHash>()
            .expect("the embedded content hash is a content hash")
    );
}

#[test]
fn the_runtime_the_stub_requires_is_the_sdk_it_is_compiled_against() {
    assert_eq!(REQUIRED_RUNTIME, format!("^{}", ostrel_sdk::SDK_VERSION));
}

struct Warehouse;

impl OrdersHandler for Warehouse {
    fn create(
        &self,
        _ctx: Ctx,
        request: pb::CreateOrderRequest,
    ) -> impl Future<Output = Result<pb::CreateOrderResponse, HandlerError<OrdersCreateError>>> + Send
    {
        std::future::ready(if request.quantity > 10 {
            Err(OrdersCreateError::InsufficientStock(pb::InsufficientStock {
                sku: request.sku,
                available: 10,
            })
            .into())
        } else {
            Ok(pb::CreateOrderResponse {
                order_id: request.order_id,
            })
        })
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
        _request: pb::CancelOrderRequest,
    ) -> impl Future<Output = Result<pb::Acknowledgement, HandlerError<OrdersMoveError>>> + Send
    {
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

struct Pricing;

impl QuotesHandler for Pricing {
    fn create(
        &self,
        _ctx: Ctx,
        _request: pb::Quote,
    ) -> impl Future<Output = Result<pb::QuoteResponse, HandlerError<QuotesCreateError>>> + Send
    {
        std::future::ready(Ok(pb::QuoteResponse { total: 0 }))
    }

    fn price(
        &self,
        _ctx: Ctx,
        _request: pb::quote::Line,
    ) -> impl Future<Output = Result<pb::QuoteResponse, HandlerError<QuotesPriceError>>> + Send
    {
        std::future::ready(Err(QuotesPriceError::InsufficientStock(
            pb::InsufficientStock {
                sku: String::new(),
                available: 0,
            },
        )
        .into()))
    }
}

fn ops(handlers: &Handlers) -> Vec<String> {
    handlers.ops().map(ToString::to_string).collect()
}

#[test]
fn a_handler_that_implements_the_generated_trait_serves_every_op_of_its_service() {
    let handlers = Warehouse
        .handlers()
        .expect("the ops of a generated stub are op ids");

    assert_eq!(
        ops(&handlers),
        [
            "acme.orders.v1.Orders/Amend",
            "acme.orders.v1.Orders/Cancel",
            "acme.orders.v1.Orders/Create",
            "acme.orders.v1.Orders/Move",
            "acme.orders.v1.Orders/Reserve",
            "acme.orders.v1.Orders/Restock",
            "acme.orders.v1.Orders/Track",
        ]
    );
}

#[test]
fn the_handlers_of_a_stub_carry_the_contract_the_stub_embeds() {
    let handlers = Pricing
        .handlers()
        .expect("the ops of a generated stub are op ids");

    assert_eq!(handlers.content_hash().as_str(), CONTENT_HASH);
    assert_eq!(handlers.descriptor_set(), DESCRIPTOR_SET);
}

#[test]
fn the_handlers_of_the_two_services_of_the_contract_are_served_together() {
    let together = Warehouse
        .handlers()
        .expect("the ops of a generated stub are op ids")
        .and(
            Pricing
                .handlers()
                .expect("the ops of a generated stub are op ids"),
        )
        .expect("both services belong to one contract");

    assert_eq!(together.ops().count(), 9);
}

#[test]
fn an_error_a_handler_declares_is_the_union_a_caller_of_the_op_decodes() {
    let declared: CallError<OrdersCreateError> = CallError::App(Declared::new(
        OrdersCreateError::InsufficientStock(pb::InsufficientStock {
            sku: "sku-1".to_owned(),
            available: 0,
        }),
        false,
        String::new(),
        ostrel_sdk::Executed::Yes,
    ));

    assert_eq!(declared.executed(), ostrel_sdk::Executed::Yes);
}

struct Feeder;

impl FeedHandler for Feeder {
    async fn watch(
        &self,
        _ctx: Ctx,
        request: pb::CancelOrderRequest,
        out: ostrel_sdk::Sender<pb::OrderEvent>,
    ) -> Result<(), HandlerError<FeedWatchError>> {
        out.send(pb::OrderEvent {
            order_id: request.order_id,
            status: "watching".to_owned(),
        })
        .await?;
        Ok(())
    }

    async fn sync(
        &self,
        _ctx: Ctx,
        mut items: ostrel_sdk::Incoming<pb::OrderEvent>,
    ) -> Result<pb::Digest, HandlerError<FeedSyncError>> {
        let mut events = 0;
        while let Some(item) = items.next().await {
            item?;
            events += 1;
        }
        Ok(pb::Digest { events })
    }

    async fn chat(
        &self,
        _ctx: Ctx,
        mut items: ostrel_sdk::Incoming<pb::OrderEvent>,
        out: ostrel_sdk::Sender<pb::OrderEvent>,
    ) -> Result<(), HandlerError<FeedChatError>> {
        while let Some(item) = items.next().await {
            out.send(item?).await?;
        }
        Ok(())
    }
}

#[test]
fn the_handler_of_a_service_of_streams_serves_each_op_by_its_pattern() {
    let handlers = Feeder.handlers().expect("three ops of one contract");

    assert_eq!(
        handlers.ops().map(ToString::to_string).collect::<Vec<_>>(),
        [Feed::CHAT, Feed::SYNC, Feed::WATCH]
    );
}
