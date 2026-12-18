//! A call queued for a responder that is idle with credits reaches it at once, and not when its Session next
//! polls for claims.

use std::time::Duration;

use ostrel_contract_fixtures::billing_contract::Invoices;
use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};

use crate::support::{
    LONG_CALL, Test, accepted, cluster_with, invoice_of, issue_call, options, until_logged,
};

/// Far beyond what any scenario waits, so a call that ends in time was claimed on a notification.
const POLL_FAR_AWAY: Duration = Duration::from_mins(10);

#[tokio::test(flavor = "multi_thread")]
async fn a_call_queued_for_an_idle_responder_on_another_node_reaches_it_without_waiting_for_the_poll()
-> Test {
    let cluster = cluster_with(ClusterOptions {
        timing: Timing {
            poll_interval: POLL_FAR_AWAY,
            ..Timing::default()
        },
        extra: Extra {
            log_level: Some("debug".to_owned()),
            ..Extra::default()
        },
        ..options(3)
    })
    .await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_credits_advertised(Invoices::ISSUE, 1).await?;
    let registered = cluster.redis.registered_ids(Invoices::ISSUE).await?;
    let [reg_id] = registered.as_slice() else {
        return Err(
            format!("the responder holds one registration of the op, not {registered:?}").into(),
        );
    };
    until_logged(
        &cluster,
        1,
        "the queue watch of the responder's registration being open on its node (else it polls, ten minutes away)",
        "a registration's queue watch is open",
        "reg_id",
        reg_id,
    )
    .await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-queued");

    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id().to_string();
    let waiting = bounded("the call ending", GRACE, handle.result());
    let started_then_released = async {
        responder
            .event("the handler starting", &format!("started {order}"), GRACE)
            .await?;
        until_logged(
            &cluster,
            0,
            "the call watch of the caller being open on its node (else it polls, ten minutes away)",
            "a call watch is open",
            "call_id",
            &call_id,
        )
        .await?;
        responder.release("held").await?;
        Ok::<(), Box<dyn std::error::Error>>(())
    };
    let (completion, released) = tokio::join!(waiting, started_then_released);
    released?;

    assert_eq!(invoice_of(completion?)?, invoice_number(&order));
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn three_calls_queued_while_three_responders_of_one_group_are_idle_each_reach_one_of_them_without_the_poll()
-> Test {
    let cluster = cluster_with(ClusterOptions {
        timing: Timing {
            poll_interval: POLL_FAR_AWAY,
            reaper_interval: POLL_FAR_AWAY,
            ..Timing::default()
        },
        extra: Extra {
            log_level: Some("debug".to_owned()),
            ..Extra::default()
        },
        ..options(3)
    })
    .await?;
    let mut responders = Vec::new();
    let mut known: Vec<String> = Vec::new();
    for node in 0..3 {
        responders.push(cluster.responder(node, "warehouse", 1)?);
        cluster
            .until_credits_advertised(Invoices::ISSUE, node + 1)
            .await?;
        let listed = cluster.redis.registered_ids(Invoices::ISSUE).await?;
        let [reg_id] = listed
            .iter()
            .filter(|id| !known.contains(id))
            .collect::<Vec<_>>()[..]
        else {
            return Err(format!("one new registration of the op, not {listed:?}").into());
        };
        until_logged(
            &cluster,
            node,
            "the queue watch of the responder's registration being open on its node (else it polls, ten minutes away)",
            "a registration's queue watch is open",
            "reg_id",
            reg_id,
        )
        .await?;
        known.push(reg_id.clone());
    }
    let caller = cluster.client(0).await?;
    let orders: Vec<String> = (0..3)
        .map(|index| Behaviour::Gate("held".to_owned()).order_id(&format!("o-chain-{index}")))
        .collect();

    let mut accepting = Vec::new();
    for order in &orders {
        accepting.push(accepted(&caller, issue_call(order, LONG_CALL)?));
    }
    let handles = futures_util::future::try_join_all(accepting).await?;
    for order in &orders {
        let started = format!("started {order}");
        let [first, second, third] = responders.as_slice() else {
            return Err("three responders".into());
        };
        tokio::select! {
            result = first.event("the order starting on the first responder", &started, GRACE) => result?,
            result = second.event("the order starting on the second responder", &started, GRACE) => result?,
            result = third.event("the order starting on the third responder", &started, GRACE) => result?,
        }
    }
    for responder in &mut responders {
        responder.release("held").await?;
    }

    for (handle, order) in handles.into_iter().zip(&orders) {
        let completion = bounded("the call ending", GRACE, handle.result()).await;
        assert_eq!(invoice_of(completion?)?, invoice_number(order));
    }
    let mut started = 0;
    for responder in &responders {
        for order in &orders {
            started += responder.settled_count(&format!("started {order}")).await?;
        }
    }
    assert_eq!(started, 3, "each call was started once, on one responder");
    Ok(())
}
