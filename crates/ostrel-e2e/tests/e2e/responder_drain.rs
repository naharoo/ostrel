//! A responder that is told to stop while a handler still runs, and will not wait for it.

use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, OutcomeCode as WireCode,
};
use ostrel_sdk::{Executed, OutcomeCode};

use crate::support::{
    LONG_CALL, Test, accepted, cluster_serving_contracts, failed, issue_call, outcome_of, recorded,
    triple,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_that_is_told_to_stop_ends_the_attempt_it_will_not_wait_for_responder_failed_drain_timeout()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Hang.order_id("drain-timeout");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    responder.terminate()?;
    let completion = bounded("the call ending", GRACE * 2, handle.result()).await?;
    let exit = responder.exited_within(GRACE).await?;

    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (
            OutcomeCode::ResponderFailed,
            Executed::Unknown,
            "DRAIN_TIMEOUT"
        )
    );
    let status = recorded(&cluster, 2, call_id).await?;
    assert_eq!(status.state(), WireState::Completed);
    assert_eq!(
        triple(outcome_of(&status)?),
        (
            WireCode::ResponderFailed,
            WireExecuted::Unknown,
            "DRAIN_TIMEOUT"
        )
    );
    assert_eq!(responder.count(&format!("started {order}")), 1);
    assert_eq!(exit.code(), Some(0));
    Ok(())
}
