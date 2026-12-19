//! A rolling restart under load: three nodes restarted one at a time, with calls in flight on the node that
//! restarts and calls made once its replacement is ready.
//!
//! The tolerance, exactly: every call ends `OK`; no call is lost; a keyed `AT_LEAST_ONCE` call is executed
//! once, counted by the responder's own log; and an unkeyed `AT_MOST_ONCE` call whose handler is running when
//! its node drains still ends `OK`, because the caller follows the node's `Moved` and the responder follows
//! its `GoAway`, so the attempt never ends.

use ostrel_contract_fixtures::example_contract::pb;
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_sdk::{CallHandle, Completion};
use prost::Message as _;

use crate::support::{
    LONG_CALL, Test, accepted, cluster_serving_contracts, create_call, invoice_of, issue_call,
    not_ready,
};

const NODES: usize = 3;
const KEYED_IN_FLIGHT: usize = 3;
const KEYED_AFTER: usize = 2;

fn created(completion: Completion, order: &str) -> Test {
    let Completion::Response(payload) = completion else {
        return Err(format!("the call of {order} was expected to answer: {completion:?}").into());
    };
    assert_eq!(
        pb::CreateOrderResponse::decode(payload.as_slice())?.order_id,
        order
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn every_call_ends_ok_once_through_three_nodes_restarted_one_at_a_time_and_no_keyed_call_runs_twice()
-> Test {
    let mut cluster = cluster_serving_contracts(NODES).await?;
    let callers = Proxy::start(vec![cluster.data_address(0)]).await?;
    let responders = Proxy::start(vec![cluster.data_address(0)]).await?;
    let mut previous: Option<ResponderProcess> = None;

    for node in 0..NODES {
        if let Some(mut finished) = previous.take() {
            finished.terminate()?;
            finished.exited_within(GRACE).await?;
        }
        let others: Vec<_> = (0..NODES)
            .filter(|other| *other != node)
            .map(|other| cluster.data_address(other))
            .collect();
        let all: Vec<_> = (0..NODES)
            .map(|other| cluster.data_address(other))
            .collect();
        callers.point_at(vec![cluster.data_address(node)]);
        responders.point_at(vec![cluster.data_address(node)]);
        let mut responder = cluster.responder_at(&responders.endpoint(), "warehouse", 4)?;
        let caller = cluster.client_of(&callers.endpoint()).await?;
        responder.until_ready(GRACE).await?;

        let gate = format!("held-{node}");
        let mut keyed: Vec<(String, CallHandle)> = Vec::new();
        for call in 0..KEYED_IN_FLIGHT {
            let order = Behaviour::Gate(gate.clone()).order_id(&format!("rolling-{node}-{call}"));
            let handle = accepted(&caller, create_call(&order, LONG_CALL)?).await?;
            keyed.push((order, handle));
        }
        let unkeyed = Behaviour::Gate(gate.clone()).order_id(&format!("rolling-{node}-unkeyed"));
        let unkeyed_handle = accepted(&caller, issue_call(&unkeyed, LONG_CALL)?).await?;
        for order in keyed.iter().map(|(order, _)| order).chain([&unkeyed]) {
            responder
                .event("a handler starting", &format!("started {order}"), GRACE)
                .await?;
        }

        callers.point_at(others.clone());
        responders.point_at(others);
        cluster.nodes[node].terminate()?;
        until("the restarting node refusing readiness", GRACE, || async {
            not_ready(cluster.nodes[node].ready_status().await)
        })
        .await?;
        responder.release(&gate).await?;
        for (order, handle) in keyed {
            let completion = bounded("a keyed result", GRACE * 3, handle.result()).await?;
            created(completion, &order)?;
            responder.exactly(&format!("started {order}"), 1).await?;
        }
        let completion = bounded("the unkeyed result", GRACE * 3, unkeyed_handle.result()).await?;
        assert_eq!(invoice_of(completion)?, invoice_number(&unkeyed));
        responder.exactly(&format!("started {unkeyed}"), 1).await?;

        cluster.replace_drained_node(node).await?;
        callers.point_at(all.clone());
        responders.point_at(all);
        let after = cluster.client_of(&callers.endpoint()).await?;
        cluster.until_serving(&after).await?;
        for call in 0..KEYED_AFTER {
            let order = Behaviour::Answer.order_id(&format!("rolling-{node}-after-{call}"));
            let completion = bounded(
                "a result after the restart",
                GRACE * 3,
                after.call(create_call(&order, LONG_CALL)?),
            )
            .await?;
            created(completion, &order)?;
            responder.exactly(&format!("started {order}"), 1).await?;
        }
        previous = Some(responder);
    }
    Ok(())
}
