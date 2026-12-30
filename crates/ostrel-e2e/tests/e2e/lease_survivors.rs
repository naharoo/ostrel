//! A running attempt whose responder is alive survives the jumps of the clock that cross a lease: its responder's
//! heartbeat renews the registrations and rebinds the attempt lease, and the helper that crosses the lease waits
//! for both.

use ostrel_contract_fixtures::example_contract::Orders;
use ostrel_e2e::session_fence::Surviving;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Executed as WireExecuted, OutcomeCode as WireCode,
};
use ostrel_sdk::Completion;

use crate::support::{
    LONGEST_CALL, Test, accepted, cluster_with, create_call, on_a_manual_clock, outcome_of,
    recorded, triple, until_call_watched, with_tokens_out_of_reach_of_the_clock,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_running_attempt_whose_responder_lives_keeps_its_lease_across_the_lease_and_is_never_redelivered()
-> Test {
    let cluster = cluster_with(with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(1))).await?;
    let mut responder = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("kept".to_owned()).order_id("surviving");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    let started = format!("started {order}");
    responder
        .event("the attempt starting", &started, GRACE)
        .await?;
    let call = call_id.to_string();

    until_call_watched(&cluster, 0, call_id).await?;
    cluster
        .advance_clock_past_the_lease_keeping(Orders::CREATE, 1, &[], &[Surviving::new(&call, 1)])
        .await?;
    responder.release("kept").await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert!(
        matches!(completion, Completion::Response(_)),
        "the call ended as {completion:?}"
    );
    let status = recorded(&cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 1);
    responder.exactly(&started, 1).await?;
    Ok(())
}
