//! The ops of the shipping contract, which set no idempotency key and so never meet a duplicate.

use ostrel_contract_fixtures::shipping_contract::{Shipments, ShipmentsClient, pb};
use ostrel_e2e::warehouse::label_number;

use crate::support::{Test, cluster_serving_shipping};
use ostrel_e2e::wait::GRACE;

#[tokio::test(flavor = "multi_thread")]
async fn the_shipping_contract_is_pushed_and_dispatch_answers_the_label_of_its_parcel() -> Test {
    let cluster = cluster_serving_shipping(2).await?;
    let responder = cluster.shipping_responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;

    let label = ShipmentsClient::new(&caller)
        .dispatch(pb::Parcel {
            parcel_id: "p-1".to_owned(),
        })
        .await?;

    assert_eq!(label.number, label_number("p-1"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn route_answers_the_label_of_its_parcel_in_the_group_the_caller_names() -> Test {
    let cluster = cluster_serving_shipping(2).await?;
    let responder = cluster.shipping_responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;

    let label = ShipmentsClient::new(&caller)
        .route(pb::Parcel {
            parcel_id: "p-2".to_owned(),
        })
        .target_group("warehouse".parse()?)
        .timeout(ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES)
        .await?;

    assert_eq!(label.number, label_number("p-2"));
    assert_eq!(Shipments::ROUTE, "acme.shipping.v1.Shipments/Route");
    Ok(())
}
