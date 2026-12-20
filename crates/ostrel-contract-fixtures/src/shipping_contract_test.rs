use ostrel_gateway_proto::canonical_descriptor_set::{ContentHash, canonicalize};
use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use ostrel_sdk::{CallError, Client, Ctx, Declared, Executed, HandlerError};

use super::*;

struct Depot;

impl ShipmentsHandler for Depot {
    fn dispatch(
        &self,
        _ctx: Ctx,
        request: pb::Parcel,
    ) -> impl Future<Output = Result<pb::Label, HandlerError<ShipmentsDispatchError>>> + Send {
        std::future::ready(Ok(pb::Label {
            number: request.parcel_id,
        }))
    }

    fn route(
        &self,
        _ctx: Ctx,
        request: pb::Parcel,
    ) -> impl Future<Output = Result<pb::Label, HandlerError<ShipmentsRouteError>>> + Send {
        std::future::ready(Ok(pb::Label {
            number: request.parcel_id,
        }))
    }

    fn weigh(
        &self,
        _ctx: Ctx,
        request: pb::Parcel,
    ) -> impl Future<Output = Result<pb::Label, HandlerError<ShipmentsWeighError>>> + Send {
        std::future::ready(Ok(pb::Label {
            number: request.parcel_id,
        }))
    }

    fn sort(
        &self,
        _ctx: Ctx,
        request: pb::Parcel,
    ) -> impl Future<Output = Result<pb::Label, HandlerError<ShipmentsSortError>>> + Send {
        std::future::ready(Ok(pb::Label {
            number: request.parcel_id,
        }))
    }
}

#[test]
fn the_op_constants_of_the_contract_are_op_ids_of_its_package() {
    for op in [
        Shipments::DISPATCH,
        Shipments::ROUTE,
        Shipments::WEIGH,
        Shipments::SORT,
    ] {
        assert_eq!(
            op.parse::<OpId>().expect("an op id").package().to_string(),
            PACKAGE,
            "{op}"
        );
    }
    assert_eq!(Shipments::DISPATCH, "acme.shipping.v1.Shipments/Dispatch");
    assert_eq!(Shipments::ROUTE, "acme.shipping.v1.Shipments/Route");
    assert_eq!(Shipments::WEIGH, "acme.shipping.v1.Shipments/Weigh");
    assert_eq!(Shipments::SORT, "acme.shipping.v1.Shipments/Sort");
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
fn the_contract_is_not_either_of_the_other_two() {
    assert_ne!(CONTENT_HASH, crate::example_contract::CONTENT_HASH);
    assert_ne!(CONTENT_HASH, crate::billing_contract::CONTENT_HASH);
}

#[test]
fn a_handler_of_the_generated_trait_serves_every_op() {
    let handlers = Depot
        .handlers()
        .expect("the ops of a generated stub are op ids");

    assert_eq!(
        handlers.ops().map(ToString::to_string).collect::<Vec<_>>(),
        [
            "acme.shipping.v1.Shipments/Dispatch",
            "acme.shipping.v1.Shipments/Route",
            "acme.shipping.v1.Shipments/Sort",
            "acme.shipping.v1.Shipments/Weigh"
        ]
    );
}

#[test]
fn the_error_dispatch_declares_is_the_union_a_caller_decodes() {
    let declared: CallError<ShipmentsDispatchError> = CallError::App(Declared::new(
        ShipmentsDispatchError::CarrierUnavailable(pb::CarrierUnavailable {
            carrier: "ups".to_owned(),
        }),
        false,
        String::new(),
        Executed::Yes,
    ));

    assert_eq!(declared.executed(), Executed::Yes);
}

#[test]
fn the_targeted_op_takes_the_group_a_caller_names() {
    fn named(client: &Client, group: GroupName) -> ShipmentsRouteCall {
        ShipmentsClient::new(client)
            .route(pb::Parcel::default())
            .target_group(group)
    }

    let declared: fn(&Client, GroupName) -> ShipmentsRouteCall = named;

    let _ = declared;
}
