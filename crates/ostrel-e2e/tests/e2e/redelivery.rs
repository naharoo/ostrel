//! An at-least-once call survives the responder that held its attempt: the attempt whose lease ends is
//! redelivered at once to the group. Executions are counted by what the handlers recorded.

use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::ostrel::gateway::v1::{Executed as WireExecuted, OutcomeCode as WireCode};
use ostrel_sdk::{Call, CallTimeout, Completion};
use ostrel_testkit::example_contract::{Orders, pb};
use prost::Message as _;

use crate::support::{
    LONG_CALL, Test, accepted, cluster_with, options, outcome_of, recorded, triple,
};

fn at_least_once(nodes: usize) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                at_least_once: true,
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(nodes)
    }
}

fn create_call(order_id: &str) -> Result<Call, Box<dyn std::error::Error>> {
    let request = pb::CreateOrderRequest {
        order_id: order_id.to_owned(),
        sku: "A-1".to_owned(),
        quantity: 1,
    };
    Ok(Call::of(Orders::CREATE.parse()?, request.encode_to_vec())
        .request_type("acme.orders.v1.CreateOrderRequest".to_owned())
        .timeout(CallTimeout::try_from(LONG_CALL)?))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_responders_at_least_once_call_is_redelivered_at_once_and_ends_ok_with_two_attempts()
-> Test {
    let cluster = cluster_with(at_least_once(1)).await?;
    let mut lost = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("redelivered");
    let handle = accepted(&caller, create_call(&order)?).await?;
    let call_id = handle.call_id();
    let started = format!("started {order}");
    lost.event("the first attempt starting", &started, GRACE)
        .await?;
    let mut standby = cluster.responder(0, "warehouse", 1)?;
    let Timing {
        lease_ttl,
        reaper_interval,
        ..
    } = cluster.timing();

    lost.kill().await?;
    standby
        .event(
            "the redelivered attempt starting",
            &started,
            lease_ttl + reaper_interval + GRACE,
        )
        .await?;
    standby.release("held").await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    let Completion::Response(payload) = completion else {
        return Err(format!("the call was expected to answer: {completion:?}").into());
    };
    assert_eq!(
        pb::CreateOrderResponse::decode(payload.as_slice())?.order_id,
        order
    );
    let status = recorded(&cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 2);
    assert_eq!(lost.count(&started), 1);
    assert_eq!(standby.count(&started), 1);
    Ok(())
}
