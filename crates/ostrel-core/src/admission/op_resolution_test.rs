use std::sync::Arc;

use ostrel_config::ConfigDuration;
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_registry::latest_revisions::LatestRevisions;

use super::*;
use crate::test_backend::FakeBackend;
use crate::test_support::{
    ORDERS_CONTRACT, backend_clock, listener, op, orders_revision, synced_revisions,
};

async fn orders() -> Arc<LatestRevisions> {
    let backend = FakeBackend::new(backend_clock());
    backend.store_revision(orders_revision(ORDERS_CONTRACT, 1));
    synced_revisions(&backend).await
}

fn rejection(resolved: Result<ResolvedOp, Rejection>) -> Option<Rejection> {
    resolved.err()
}

#[tokio::test]
async fn an_op_exposed_on_the_listener_resolves_to_its_latest_revision_policy_and_request_schema() {
    let latest = orders().await;

    let resolved = resolve_op(
        &latest,
        "acme.orders.v1.Orders/Create",
        &listener("internal"),
    )
    .unwrap();

    assert_eq!(
        (
            resolved.id.clone(),
            resolved.revision.meta().revision.get(),
            resolved.deprecated,
            resolved.exchange_pattern,
            resolved.policy.timeout.value,
            resolved.request_schema.message().full_name().to_owned(),
        ),
        (
            op("acme.orders.v1.Orders/Create"),
            1,
            false,
            ExchangePattern::RequestResponse,
            ConfigDuration::from_secs(30),
            "acme.orders.v1.CreateOrder".to_owned(),
        )
    );
}

#[tokio::test]
async fn a_deprecated_op_resolves_as_deprecated() {
    let latest = orders().await;

    let resolved = resolve_op(
        &latest,
        "acme.orders.v1.Orders/Legacy",
        &listener("internal"),
    );

    assert_eq!(
        resolved.map(|resolved| resolved.deprecated).ok(),
        Some(true)
    );
}

#[tokio::test]
async fn the_exchange_pattern_comes_from_the_rpc() {
    let latest = orders().await;

    let patterns = ["Watch", "Upload"].map(|method| {
        resolve_op(
            &latest,
            &format!("acme.orders.v1.Orders/{method}"),
            &listener("internal"),
        )
        .map(|resolved| resolved.exchange_pattern)
        .ok()
    });

    assert_eq!(
        patterns,
        [
            Some(ExchangePattern::RequestStream),
            Some(ExchangePattern::StreamRequest)
        ]
    );
}

#[tokio::test]
async fn text_that_is_no_op_id_is_an_unknown_op() {
    let latest = orders().await;

    let rejected = ["", "acme.orders.v1.Orders", "Orders/Create"]
        .map(|text| rejection(resolve_op(&latest, text, &listener("internal"))));

    assert_eq!(
        rejected,
        [
            Some(Rejection::UnknownOp),
            Some(Rejection::UnknownOp),
            Some(Rejection::UnknownOp)
        ]
    );
}

#[tokio::test]
async fn an_op_of_a_contract_the_node_does_not_hold_is_unknown() {
    let latest = orders().await;

    assert_eq!(
        rejection(resolve_op(
            &latest,
            "acme.billing.v1.Billing/Charge",
            &listener("internal")
        )),
        Some(Rejection::UnknownOp)
    );
}

#[tokio::test]
async fn an_op_its_contract_does_not_declare_is_unknown() {
    let latest = orders().await;

    assert_eq!(
        rejection(resolve_op(
            &latest,
            "acme.orders.v1.Orders/Cancel",
            &listener("internal")
        )),
        Some(Rejection::UnknownOp)
    );
}

#[tokio::test]
async fn an_op_exposed_only_on_other_labels_is_not_exposed_on_the_listener() {
    let latest = orders().await;

    assert_eq!(
        rejection(resolve_op(
            &latest,
            "acme.orders.v1.Orders/Lookup",
            &listener("internal")
        )),
        Some(Rejection::OpNotExposed)
    );
}

#[tokio::test]
async fn an_op_exposed_on_several_labels_resolves_on_each_of_their_listeners() {
    let latest = orders().await;

    let resolved = ["internal", "public"].map(|name| {
        resolve_op(&latest, "acme.orders.v1.Orders/Shared", &listener(name))
            .map(|resolved| resolved.id)
            .ok()
    });

    assert_eq!(
        resolved,
        [
            Some(op("acme.orders.v1.Orders/Shared")),
            Some(op("acme.orders.v1.Orders/Shared"))
        ]
    );
}

#[tokio::test]
async fn an_invalid_op_exposed_on_the_listener_is_policy_invalid() {
    let latest = orders().await;

    assert_eq!(
        rejection(resolve_op(
            &latest,
            "acme.orders.v1.Orders/Slow",
            &listener("internal")
        )),
        Some(Rejection::OpInvalid)
    );
}

#[tokio::test]
async fn an_invalid_op_not_exposed_on_the_listener_is_not_exposed() {
    let latest = orders().await;

    assert_eq!(
        rejection(resolve_op(
            &latest,
            "acme.orders.v1.Orders/SlowPublic",
            &listener("internal")
        )),
        Some(Rejection::OpNotExposed)
    );
}

#[tokio::test]
async fn an_invalid_op_whose_options_do_not_read_is_policy_invalid_where_it_is_exposed() {
    let latest = orders().await;

    let rejected = ["internal", "public"].map(|name| {
        rejection(resolve_op(
            &latest,
            "acme.orders.v1.Orders/Garbled",
            &listener(name),
        ))
    });

    assert_eq!(
        rejected,
        [Some(Rejection::OpInvalid), Some(Rejection::OpNotExposed)]
    );
}

#[tokio::test]
async fn a_listener_that_carries_the_exchange_pattern_and_dispatch_supports_the_op() {
    let latest = orders().await;
    let upload = resolve_op(
        &latest,
        "acme.orders.v1.Orders/Upload",
        &listener("internal"),
    )
    .unwrap();

    assert_eq!(
        check_listener_support(&upload, &listener("internal")),
        Ok(())
    );
}

#[tokio::test]
async fn a_listener_that_cannot_carry_the_exchange_pattern_is_unsupported() {
    let latest = orders().await;
    let upload = resolve_op(
        &latest,
        "acme.orders.v1.Orders/Upload",
        &listener("internal-http"),
    )
    .unwrap();

    assert_eq!(
        check_listener_support(&upload, &listener("internal-http")),
        Err(Rejection::ListenerUnsupported {
            exchange_pattern: ExchangePattern::StreamRequest,
            dispatch: Dispatch::Unicast,
        })
    );
}

#[tokio::test]
async fn an_op_no_listener_can_serve_is_not_exposed_on_those_labels() {
    let latest = orders().await;

    assert_eq!(
        rejection(resolve_op(
            &latest,
            "acme.orders.v1.Orders/Upload",
            &listener("public")
        )),
        Some(Rejection::OpNotExposed)
    );
}
