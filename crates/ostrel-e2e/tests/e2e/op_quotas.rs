//! The quotas an op's own contract declares, through the generated client: `Shipments/Weigh` holds a rate
//! quota of one call a token, and `Shipments/Sort` holds a concurrency quota of four that each node enforces
//! for its share. The cluster's config writes no quota here, so every throttle is the contract's. The window of
//! a rate quota is crossed on the manual clock of the nodes, never by waiting.

use std::error::Error;
use std::time::Duration;

use ostrel_e2e::retry_wait::Wait;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_sdk::{CallError, Client};
use ostrel_testkit::shipping_contract::{Shipments, ShipmentsClient, pb};

use crate::quotas::{
    CALL_TIMEOUT, EARLY, Ended, REST, WHOLE, admit_tries, first_call_made, hold_parcels, ok,
    op_quota_options, since_the_first_call, throttled, written_with_every_call_counted,
};
use crate::support::{Test, cluster_serving_shipping_with, sort_call};

/// A `Shipments/Weigh` of `parcel_id` through the generated client, ended as the call's outcome says.
async fn weighed(
    shipments: &ShipmentsClient,
    parcel_id: &str,
    whole: Duration,
) -> Result<Ended, Box<dyn Error>> {
    first_call_made();
    let call = shipments.weigh(pb::Parcel {
        parcel_id: parcel_id.to_owned(),
    });
    let result = bounded("the weigh ending", GRACE * 4, async { call.await }).await?;
    Ok(match result {
        Ok(_) => ok(),
        Err(CallError::Ostrel(failure)) => (
            failure.code(),
            failure.executed(),
            failure.detail_code().to_owned(),
            Wait::of(failure.retry_after(), whole, since_the_first_call()),
        ),
        Err(declared @ CallError::App(_)) => {
            return Err(format!("the weigh ended with a declared error: {declared}").into());
        }
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ops_own_rate_quota_admits_its_burst_throttles_the_next_call_and_admits_again_once_the_manual_clock_has_passed_the_token()
-> Test {
    let cluster = cluster_serving_shipping_with(op_quota_options(1)).await?;
    let _responder = cluster.shipping_responder(0, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let shipments = ShipmentsClient::new(&caller);
    let baseline = written_with_every_call_counted(&cluster).await?;
    let tries_before = admit_tries(&cluster).await?;

    let first = weighed(&shipments, "w0", WHOLE).await?;
    let spent = weighed(&shipments, "w1", WHOLE).await?;
    cluster
        .advance_clock_renewing(EARLY, Shipments::WEIGH, 1)
        .await?;
    let before_the_token = weighed(&shipments, "w2", REST).await?;
    cluster.advance_clock(REST).await?;
    let after_the_token = weighed(&shipments, "w3", WHOLE).await?;
    let spent_again = weighed(&shipments, "w4", WHOLE).await?;

    assert_eq!(first, ok());
    assert_eq!(spent, throttled(Wait::Whole));
    assert_eq!(before_the_token, throttled(Wait::Whole));
    assert_eq!(after_the_token, ok());
    assert_eq!(spent_again, throttled(Wait::Whole));
    let end = written_with_every_call_counted(&cluster).await?;
    assert_eq!(end.admitted - baseline.admitted, 2.0, "the calls admitted");
    assert_eq!(
        admit_tries(&cluster).await? - tries_before,
        5.0,
        "every call asked the Backend once, and three of them were throttled"
    );
    let written_since: Vec<_> = end
        .call_keys
        .iter()
        .filter(|key| !baseline.call_keys.contains(key))
        .collect();
    assert_eq!(
        written_since.len(),
        2,
        "a throttled call writes no call: {written_since:?} of {:?}",
        end.call_keys
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ops_own_local_concurrency_quota_holds_each_node_to_its_share_and_a_slot_is_free_when_its_call_ends()
-> Test {
    let cluster = cluster_serving_shipping_with(op_quota_options(2)).await?;
    let mut responder = cluster.shipping_responder(0, "warehouse", 8)?;
    let (first, second) = (cluster.client(0).await?, cluster.client(1).await?);
    cluster.until_serving(&first).await?;
    let holding = hold_parcels(&first, &responder, "held", 2, sort_call).await?;

    let third_on_the_same_node = sorted(&first, "third").await?;
    let first_on_the_other_node = sorted(&second, "other-node").await?;
    responder.release("held").await?;
    for handle in holding {
        bounded("a held parcel ending", GRACE, handle.result()).await?;
    }
    let after_the_release = sorted(&first, "after").await?;

    assert_eq!(
        third_on_the_same_node,
        throttled(Wait::Zero),
        "the node's share is two, though two of the contract's four are free"
    );
    assert_eq!(first_on_the_other_node, ok());
    assert_eq!(after_the_release, ok());
    Ok(())
}

async fn sorted(client: &Client, parcel_id: &str) -> Result<Ended, Box<dyn Error>> {
    crate::quotas::ended(client, sort_call(parcel_id, CALL_TIMEOUT)?, WHOLE).await
}
