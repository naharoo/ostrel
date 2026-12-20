//! A responder that is told to stop while a handler still runs, and will not wait for it.

use ostrel_e2e::frame_relay::{Direction, FrameRelay, Rpc};
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, OutcomeCode as WireCode,
};
use ostrel_sdk::{Executed, OutcomeCode};

use crate::support::{
    LONG_CALL, Test, accepted, cluster_serving_contracts, failed, invoice_of, issue_call,
    outcome_of, recorded, triple,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_that_is_told_to_stop_ends_the_attempt_it_will_not_wait_for_responder_failed_drain_timeout()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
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
    responder.exactly(&format!("started {order}"), 1).await?;
    assert_eq!(exit.code(), Some(0));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn calls_the_node_claimed_before_it_read_the_drain_still_arrive_and_every_one_ends_ok() -> Test
{
    let cluster = cluster_serving_contracts(3).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(1)]).await?;
    let mut responder = cluster.responder_through(&relay.endpoint(), 1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    relay.hold(Rpc::Session, Direction::ToClient);
    let first = Behaviour::Answer.order_id("drain-claimed-1");
    let second = Behaviour::Answer.order_id("drain-claimed-2");
    let first_call = accepted(&caller, issue_call(&first, LONG_CALL)?).await?;
    let second_call = accepted(&caller, issue_call(&second, LONG_CALL)?).await?;
    relay
        .until_count(
            "the node claiming both calls for the responder",
            Rpc::Session,
            Direction::ToClient,
            "Invocation",
            2,
            GRACE,
        )
        .await?;

    responder.terminate()?;
    relay
        .until_count(
            "the node reading the drain",
            Rpc::Session,
            Direction::ToNode,
            "Drain",
            1,
            GRACE,
        )
        .await?;
    relay
        .until_count(
            "the node answering the drain",
            Rpc::Session,
            Direction::ToClient,
            "Drained",
            1,
            GRACE,
        )
        .await?;
    assert!(!responder.has_reported(&format!("started {first}")));
    assert!(!responder.has_reported(&format!("started {second}")));
    relay.release(Rpc::Session, Direction::ToClient);

    let first_done = bounded("the first result", GRACE * 3, first_call.result()).await?;
    let second_done = bounded("the second result", GRACE * 3, second_call.result()).await?;
    let exit = responder.exited_within(GRACE).await?;

    assert_eq!(invoice_of(first_done)?, invoice_number(&first));
    assert_eq!(invoice_of(second_done)?, invoice_number(&second));
    responder.exactly(&format!("started {first}"), 1).await?;
    responder.exactly(&format!("started {second}"), 1).await?;
    assert_eq!(exit.code(), Some(0));
    Ok(())
}
