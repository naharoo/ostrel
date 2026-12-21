//! A streaming op whose window holds no item is refused where a contract is pushed, and one that holds an item
//! is accepted.

use ostrel_contract_fixtures::billing_contract;
use ostrel_e2e::descriptors::Contract;
use ostrel_gateway_proto::ostrel::StreamOptions;
use ostrel_gateway_proto::ostrel::gateway::v1::ExchangePattern;

use crate::support::{BILLING_PACKAGE, Test, cluster_serving_contracts};

fn window_of(items: u32) -> impl FnOnce(&mut ostrel_gateway_proto::ostrel::OpOptions) {
    move |options| {
        options.stream = Some(StreamOptions {
            window_items: Some(items),
            ..StreamOptions::default()
        });
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_of_a_streaming_op_with_no_window_of_items_is_refused_and_one_with_a_window_of_one_item_is_accepted()
-> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let streaming = Contract::of(billing_contract::DESCRIPTOR_SET)?.with_rpc_of_pattern(
        "Invoices",
        "Watch",
        ExchangePattern::RequestStream,
    )?;
    let empty = streaming
        .clone()
        .with_op_options("Invoices", "Watch", window_of(0))?;
    let single = streaming.with_op_options("Invoices", "Watch", window_of(1))?;

    let refused = cluster
        .push(0, BILLING_PACKAGE, &empty.descriptor_set)
        .await?;
    let accepted = cluster
        .push(0, BILLING_PACKAGE, &single.descriptor_set)
        .await?;

    assert_eq!(refused.status, 422, "{:?}", refused.body);
    assert_eq!(refused.body["type"], "urn:ostrel:control:contract-rejected");
    assert_eq!(
        refused.body["errors"],
        serde_json::json!([{
            "code": "STREAM_WINDOW_ITEMS",
            "message": "the `REQUEST_STREAM` exchange pattern needs `stream.window_items` of at least 1, not 0",
            "path": "acme.billing.v1.Invoices/Watch#ostrel.op.stream.window_items"
        }])
    );
    assert_eq!(accepted.status, 200, "{:?}", accepted.body);
    Ok(())
}

fn window_of_bytes(
    window: u64,
    largest: u64,
) -> impl FnOnce(&mut ostrel_gateway_proto::ostrel::OpOptions) {
    move |options| {
        options.stream = Some(StreamOptions {
            window_bytes: Some(window),
            max_item_bytes: Some(largest),
            ..StreamOptions::default()
        });
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_of_a_streaming_op_whose_window_of_bytes_is_below_its_largest_item_is_refused_and_one_that_holds_it_is_accepted()
-> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let streaming = Contract::of(billing_contract::DESCRIPTOR_SET)?.with_rpc_of_pattern(
        "Invoices",
        "Watch",
        ExchangePattern::RequestStream,
    )?;
    let below = streaming
        .clone()
        .with_op_options("Invoices", "Watch", window_of_bytes(99, 100))?;
    let holding = streaming.with_op_options("Invoices", "Watch", window_of_bytes(100, 100))?;

    let refused = cluster
        .push(0, BILLING_PACKAGE, &below.descriptor_set)
        .await?;
    let accepted = cluster
        .push(0, BILLING_PACKAGE, &holding.descriptor_set)
        .await?;

    assert_eq!(refused.status, 422, "{:?}", refused.body);
    assert_eq!(
        refused.body["errors"],
        serde_json::json!([{
            "code": "STREAM_WINDOW_BYTES",
            "message": "the `REQUEST_STREAM` exchange pattern needs `stream.window_bytes` of at least `stream.max_item_bytes`, 100 bytes, not 99",
            "path": "acme.billing.v1.Invoices/Watch#ostrel.op.stream.window_bytes"
        }])
    );
    assert_eq!(accepted.status, 200, "{:?}", accepted.body);
    Ok(())
}

/// A cluster whose defaults make every op retry four times: a streaming op ignores them and is
/// accepted, and one that asks for retries itself is refused `RETRY_STREAMS`.
#[tokio::test(flavor = "multi_thread")]
async fn a_streaming_op_ignores_the_retry_attempts_its_cluster_sets_and_one_that_asks_for_them_itself_is_refused()
-> Test {
    use crate::support::{cluster_with, retry_policy, retrying};
    let cluster = cluster_with(retrying(1, retry_policy())).await?;
    let streaming = Contract::of(billing_contract::DESCRIPTOR_SET)?.with_rpc_of_pattern(
        "Invoices",
        "Watch",
        ExchangePattern::RequestStream,
    )?;
    let inheriting = streaming
        .clone()
        .with_op_options("Invoices", "Watch", window_of(1))?;
    let asking = streaming.with_op_options("Invoices", "Watch", |options| {
        window_of(1)(options);
        options.retry = Some(ostrel_gateway_proto::ostrel::Retry {
            max_attempts: Some(3),
            ..ostrel_gateway_proto::ostrel::Retry::default()
        });
    })?;

    let accepted = cluster
        .push(0, BILLING_PACKAGE, &inheriting.descriptor_set)
        .await?;
    let refused = cluster
        .push(0, BILLING_PACKAGE, &asking.descriptor_set)
        .await?;

    assert_eq!(accepted.status, 200, "{:?}", accepted.body);
    assert_eq!(refused.status, 422, "{:?}", refused.body);
    assert_eq!(refused.body["errors"][0]["code"], "RETRY_STREAMS");
    Ok(())
}
