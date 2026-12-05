use ostrel_proto::canonical_descriptor_set::{ContentHash, canonicalize};
use ostrel_proto::identifiers::OpId;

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
    async fn create(
        &self,
        _ctx: Ctx,
        request: pb::CreateOrderRequest,
    ) -> Result<pb::CreateOrderResponse, OrdersCreateError> {
        if request.quantity > 10 {
            return Err(OrdersCreateError::InsufficientStock(pb::InsufficientStock {
                sku: request.sku,
                available: 10,
            }));
        }
        Ok(pb::CreateOrderResponse {
            order_id: request.order_id,
        })
    }

    async fn cancel(
        &self,
        _ctx: Ctx,
        _request: pb::CancelOrderRequest,
    ) -> Result<pb::Acknowledgement, OrdersCancelError> {
        Ok(pb::Acknowledgement {})
    }

    async fn reserve(
        &self,
        _ctx: Ctx,
        _request: pb::ReserveRequest,
    ) -> Result<pb::Acknowledgement, OrdersReserveError> {
        Ok(pb::Acknowledgement {})
    }

    async fn track(
        &self,
        _ctx: Ctx,
        _request: pb::TrackRequest,
    ) -> Result<pb::Acknowledgement, OrdersTrackError> {
        Ok(pb::Acknowledgement {})
    }

    async fn r#move(
        &self,
        _ctx: Ctx,
        _request: pb::CancelOrderRequest,
    ) -> Result<pb::Acknowledgement, OrdersMoveError> {
        Ok(pb::Acknowledgement {})
    }
}

struct Pricing;

impl QuotesHandler for Pricing {
    async fn create(
        &self,
        _ctx: Ctx,
        _request: pb::Quote,
    ) -> Result<pb::QuoteResponse, QuotesCreateError> {
        Ok(pb::QuoteResponse { total: 0 })
    }

    async fn price(
        &self,
        _ctx: Ctx,
        _request: pb::quote::Line,
    ) -> Result<pb::QuoteResponse, QuotesPriceError> {
        Err(QuotesPriceError::InsufficientStock(pb::InsufficientStock {
            sku: String::new(),
            available: 0,
        }))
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
            "acme.orders.v1.Orders/Cancel",
            "acme.orders.v1.Orders/Create",
            "acme.orders.v1.Orders/Move",
            "acme.orders.v1.Orders/Reserve",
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

    assert_eq!(together.ops().count(), 7);
}

#[test]
fn an_error_a_handler_declares_is_the_union_a_caller_of_the_op_decodes() {
    let declared: CallError<OrdersCreateError> =
        CallError::App(OrdersCreateError::InsufficientStock(pb::InsufficientStock {
            sku: "sku-1".to_owned(),
            available: 0,
        }));

    assert_eq!(declared.executed(), ostrel_sdk::Executed::Yes);
}
