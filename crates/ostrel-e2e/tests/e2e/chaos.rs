//! Nodes and processes that die under calls.

use std::time::Duration;

use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};

use crate::support::{Test, accepted, cluster_serving_contracts, invoice_of, issue_call};

const LONG_CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;
const CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;

#[tokio::test(flavor = "multi_thread")]
async fn the_nodes_of_both_the_caller_and_the_responder_die_and_a_third_node_carries_the_one_result()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let in_front_of_caller = Proxy::start(vec![cluster.data_address(0)]).await?;
    let in_front_of_responder = Proxy::start(vec![cluster.data_address(1)]).await?;
    let mut responder = cluster.responder_at(&in_front_of_responder.endpoint(), "warehouse", 4)?;
    let caller = cluster.client_of(&in_front_of_caller.endpoint()).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-chaos-1");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL_TIMEOUT)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    cluster.nodes[0].kill().await?;
    cluster.nodes[1].kill().await?;
    in_front_of_caller.point_at(vec![cluster.data_address(2)]);
    in_front_of_responder.point_at(vec![cluster.data_address(2)]);
    responder.release("held").await?;
    let completion = bounded("the result", GRACE * 3, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_that_resumed_on_another_node_is_given_the_calls_made_after_it_resumed() -> Test
{
    let mut cluster = cluster_serving_contracts(3).await?;
    let in_front_of_responder = Proxy::start(vec![cluster.data_address(1)]).await?;
    let responder = cluster.responder_at(&in_front_of_responder.endpoint(), "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;

    cluster.nodes[1].kill().await?;
    in_front_of_responder.point_at(vec![cluster.data_address(2)]);
    cluster.until_serving(&caller).await?;

    let completion = caller.call(issue_call("after-resume", CALL_TIMEOUT)?).await;
    assert_eq!(invoice_of(completion)?, invoice_number("after-resume"));
    responder.exactly("started after-resume", 1).await?;
    Ok(())
}
