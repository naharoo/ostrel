//! A node told to drain: what it stops doing at once, what it hands over, and when it exits.

use std::time::Duration;

use ostrel_e2e::node_config::Timing;
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use tokio::net::TcpStream;

use crate::support::{
    Test, accepted, cluster_serving_contracts, invoice_of, issue_call, not_ready,
};

const LONG_CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;

#[tokio::test(flavor = "multi_thread")]
async fn a_draining_node_stops_being_ready_and_moves_its_caller_to_another_node_which_still_gets_the_result()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let in_front_of_caller = Proxy::start(vec![cluster.data_address(0)]).await?;
    let mut responder = cluster.responder(1, "warehouse", 4)?;
    let caller = cluster.client_of(&in_front_of_caller.endpoint()).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-drain-1");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL_TIMEOUT)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    cluster.nodes[0].terminate()?;
    in_front_of_caller.point_at(vec![cluster.data_address(2)]);
    until("the draining node refusing readiness", GRACE, || async {
        not_ready(cluster.nodes[0].ready_status().await)
    })
    .await?;
    responder.release("held").await?;
    let completion = bounded("the result", GRACE * 3, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    let drain_timeout = cluster.timing().drain_timeout;
    let exit = cluster.nodes[0]
        .exited_within(drain_timeout + GRACE)
        .await?;
    assert_eq!(exit.code(), Some(0));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_follows_the_go_away_of_a_draining_node_and_its_attempt_ends_ok_not_responder_lost()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let in_front_of_responder = Proxy::start(vec![cluster.data_address(1)]).await?;
    let mut responder = cluster.responder_at(&in_front_of_responder.endpoint(), "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-drain-2");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL_TIMEOUT)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    cluster.nodes[1].terminate()?;
    in_front_of_responder.point_at(vec![cluster.data_address(2)]);
    responder.release("held").await?;
    let completion = bounded("the result", GRACE * 3, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    responder.exactly(&format!("started {order}"), 1).await?;
    let drain_timeout = cluster.timing().drain_timeout;
    let exit = cluster.nodes[1]
        .exited_within(drain_timeout + GRACE)
        .await?;
    assert_eq!(exit.code(), Some(0));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_in_flight_is_unaffected_by_the_drain_of_a_node_that_holds_neither_side_of_it()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let mut responder = cluster.responder(1, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-drain-3");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL_TIMEOUT)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    cluster.nodes[2].terminate()?;
    let drain_timeout = cluster.timing().drain_timeout;
    let exit = cluster.nodes[2]
        .exited_within(drain_timeout + GRACE)
        .await?;
    responder.release("held").await?;
    let completion = bounded("the result", GRACE * 3, handle.result()).await?;

    assert_eq!(exit.code(), Some(0));
    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_with_an_idle_connection_that_never_closes_still_drains_and_exits_zero() -> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let stuck = TcpStream::connect(cluster.data_address(0)).await?;
    let Timing { drain_timeout, .. } = cluster.timing();

    cluster.nodes[0].terminate()?;
    let exit = cluster.nodes[0]
        .exited_within(drain_timeout + GRACE)
        .await?;

    assert_eq!(exit.code(), Some(0));
    drop(stuck);
    Ok(())
}
