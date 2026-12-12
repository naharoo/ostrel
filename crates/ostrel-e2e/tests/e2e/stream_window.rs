//! A streaming op whose window holds no item is refused where a contract is pushed, and one that holds an item
//! is accepted.

use ostrel_e2e::descriptors::Contract;
use ostrel_proto::ostrel::StreamOptions;
use ostrel_proto::ostrel::gateway::v1::ExchangePattern;
use ostrel_testkit::billing_contract;

use crate::support::{BILLING_PACKAGE, Test, cluster_serving_contracts};

fn window_of(items: u32) -> impl FnOnce(&mut ostrel_proto::ostrel::OpOptions) {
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
