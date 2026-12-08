//! The group a call reaches: the one a caller names on a targeted op, and what happens to a call that names
//! a group wrongly.

use std::time::Duration;

use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::wait::{GRACE, until};
use ostrel_e2e::warehouse::label_number;
use ostrel_sdk::{Client, Completion, Executed, OutcomeCode, RejectReason};
use ostrel_testkit::shipping_contract::pb as shipping;
use prost::Message as _;

use crate::support::{Test, cluster_serving_shipping, dispatch_call, failed, route_call, written};

const CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;

fn label_of(completion: Completion) -> Result<String, Box<dyn std::error::Error>> {
    match completion {
        Completion::Response(payload) => Ok(shipping::Label::decode(payload.as_slice())?.number),
        other @ (Completion::Declared(_) | Completion::Failed(_)) => {
            Err(format!("the call was expected to answer, and ended {other:?}").into())
        }
    }
}

/// Waits until `group` answers a targeted call, which a call to a group that has not registered yet cannot
/// tell from a group that serves nothing.
async fn until_group_serves(
    cluster: &Cluster,
    caller: &Client,
    group: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    cluster.until_serving(caller).await?;
    until("the group serving", GRACE * 3, || async {
        let call = route_call("probe", CALL_TIMEOUT)
            .ok()?
            .target_group(group.parse().ok()?);
        matches!(caller.call(call).await, Completion::Response(_)).then_some(())
    })
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_targeted_call_reaches_only_the_responder_of_the_group_it_names() -> Test {
    let cluster = cluster_serving_shipping(3).await?;
    let north = cluster.shipping_responder(1, "north", 2)?;
    let south = cluster.shipping_responder(2, "south", 2)?;
    let caller = cluster.client(0).await?;
    until_group_serves(&cluster, &caller, "north").await?;
    until_group_serves(&cluster, &caller, "south").await?;

    let mut labels = Vec::new();
    for round in 0..4 {
        for (group, parcel) in [
            ("north", format!("to-north-{round}")),
            ("south", format!("to-south-{round}")),
        ] {
            let completion = caller
                .call(route_call(&parcel, CALL_TIMEOUT)?.target_group(group.parse()?))
                .await;
            labels.push((label_of(completion)?, parcel));
        }
    }

    for (label, parcel) in &labels {
        assert_eq!(label, &label_number(parcel));
    }
    for round in 0..4 {
        north
            .exactly(&format!("started to-north-{round}"), 1)
            .await?;
        north
            .exactly(&format!("started to-south-{round}"), 0)
            .await?;
        south
            .exactly(&format!("started to-south-{round}"), 1)
            .await?;
        south
            .exactly(&format!("started to-north-{round}"), 0)
            .await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_targeted_call_to_a_group_nobody_serves_ends_no_responders_with_executed_no() -> Test {
    let cluster = cluster_serving_shipping(2).await?;
    let north = cluster.shipping_responder(1, "north", 2)?;
    let caller = cluster.client(0).await?;
    until_group_serves(&cluster, &caller, "north").await?;

    let completion = caller
        .call(route_call("to-nowhere", CALL_TIMEOUT)?.target_group("south".parse()?))
        .await;

    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::NoResponders, Executed::No, "")
    );
    north.exactly("started to-nowhere", 0).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_targeted_op_called_without_a_target_group_is_rejected_invalid_argument_and_nothing_is_written()
-> Test {
    let cluster = cluster_serving_shipping(2).await?;
    let before = written(&cluster).await?;
    let caller = cluster.client(1).await?;

    let completion = caller.call(route_call("untargeted", CALL_TIMEOUT)?).await;

    let failure = failed(completion)?;
    assert_eq!(
        (
            failure.code(),
            failure.executed(),
            failure.reject_reason(),
            failure.detail_code()
        ),
        (
            OutcomeCode::Rejected,
            Executed::No,
            RejectReason::InvalidArgument,
            ""
        )
    );
    assert_eq!(written(&cluster).await?, before);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_target_group_on_an_op_that_is_not_targeted_is_rejected_invalid_argument_and_nothing_is_written()
-> Test {
    let cluster = cluster_serving_shipping(2).await?;
    let _responder = cluster.shipping_responder(1, "north", 2)?;
    let caller = cluster.client(0).await?;
    until_group_serves(&cluster, &caller, "north").await?;
    let before = written(&cluster).await?;

    let completion = caller
        .call(dispatch_call("p-1", CALL_TIMEOUT)?.target_group("north".parse()?))
        .await;

    let failure = failed(completion)?;
    assert_eq!(
        (
            failure.code(),
            failure.executed(),
            failure.reject_reason(),
            failure.detail_code()
        ),
        (
            OutcomeCode::Rejected,
            Executed::No,
            RejectReason::InvalidArgument,
            ""
        )
    );
    assert_eq!(written(&cluster).await?, before);
    Ok(())
}
