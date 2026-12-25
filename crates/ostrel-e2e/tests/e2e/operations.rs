//! A node asked to stop, and a Backend that stops answering.

use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_contract_fixtures::billing_contract::Invoices;
use ostrel_core::armed_waits::{BACKEND_PROBE_LABEL, NODE_LEASE_HEARTBEAT_LABEL, reaper_label};
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::registration_credits::renewed;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Executed as WireExecuted, OutcomeCode as WireCode,
};

use crate::support::{
    HEARTBEAT_THAT_RENEWS, Test, accepted, cluster_serving_contracts, cluster_with, create_call,
    invoice_of, issue_call, not_ready, options, outcome_of, recorded, triple,
};

/// A lease no real delay of the machine reaches: the outage that is shorter than it lasts one second, and no
/// scenario that uses it waits for it. The heartbeat flows, which the renewal that follows the outage needs.
const LEASE_NO_DELAY_REACHES: Duration = Duration::from_mins(15);
/// A lease that a clock moved by one second more than it crosses, and that no scenario that holds it waits for.
const LEASE_OF_AN_OUTAGE: Duration = Duration::from_mins(9);
const LONG_CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;

#[tokio::test(flavor = "multi_thread")]
async fn sigint_drains_a_node_as_sigterm_does_and_its_caller_moves_to_another_node_and_gets_the_result()
-> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let in_front_of_caller = Proxy::start(vec![cluster.data_address(0)]).await?;
    let mut responder = cluster.responder(1, "warehouse", 4)?;
    let caller = cluster.client_of(&in_front_of_caller.endpoint()).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-sigint");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL_TIMEOUT)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    cluster.nodes[0].interrupt()?;
    in_front_of_caller.point_at(vec![cluster.data_address(2)]);
    until("the interrupted node refusing readiness", GRACE, || async {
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

fn long_lease() -> ClusterOptions {
    ClusterOptions {
        timing: Timing {
            heartbeat_interval: HEARTBEAT_THAT_RENEWS,
            lease_ttl: LEASE_NO_DELAY_REACHES,
            ..Timing::default()
        },
        extra: Extra {
            options: ConfigOptions {
                op_timeout: Some(LONG_CALL_TIMEOUT),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        ..options(3)
    }
}

async fn until_every_node_is(cluster: &Cluster, ready: bool) -> Test {
    until(
        "every node's readiness",
        Duration::from_secs(30),
        || async {
            for node in &cluster.nodes {
                match node.ready_status().await {
                    Ok(status) if (status == Some(200)) == ready => {}
                    _ => return None,
                }
            }
            Some(())
        },
    )
    .await?;
    Ok(())
}

/// Every node reaches Redis through a relay the scenario holds; a node never gives up on a held command by the
/// clock, as the harness's default command timeout is out of reach.
fn through_relays() -> ClusterOptions {
    let long = long_lease();
    ClusterOptions {
        extra: Extra {
            redis_relay: true,
            ..long.extra.clone()
        },
        ..long
    }
}

/// The outage is shorter than a lease because it ends on the condition that every node met it, and that wait
/// fails at `GRACE`, far below the lease; it is no hold of a chosen length.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_survives_a_redis_that_stops_answering_for_less_than_a_lease_and_ends_ok() -> Test {
    let cluster = cluster_with(through_relays()).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-paused");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL_TIMEOUT)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let relays: Vec<&Proxy> = cluster
        .nodes
        .iter()
        .filter_map(|node| node.backend_relay())
        .collect();
    assert_eq!(relays.len(), cluster.nodes.len());

    for relay in &relays {
        relay.hold().await;
    }
    until("every node's Backend command held", GRACE, || async {
        relays
            .iter()
            .all(|relay| relay.held_commands() >= 1)
            .then_some(())
    })
    .await?;
    let leased_until = cluster
        .redis
        .registrations(Invoices::ISSUE)
        .await?
        .iter()
        .map(|registration| registration.expires_at)
        .max()
        .ok_or("the responder holds no registration")?;
    for relay in &relays {
        relay.release();
    }
    responder.release("held").await?;
    let completion = bounded("the result", GRACE * 3, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    responder.exactly(&format!("started {order}"), 1).await?;
    let ended = recorded(&cluster, 1, call_id).await?;
    let outcome = outcome_of(&ended)?;
    assert_eq!(triple(outcome), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(outcome.attempts, 1);
    until(
        "the registration renewed after the release",
        GRACE,
        || async {
            let listed = cluster.redis.registrations(Invoices::ISSUE).await.ok()?;
            renewed(&listed, leased_until.saturating_add(1), 1).then_some(())
        },
    )
    .await?;
    until_every_node_is(&cluster, true).await?;
    Ok(())
}

/// Every node reaches Redis through a relay the scenario holds, on a clock the scenario moves. The lease is
/// shorter than a call's timeout, so that a clock moved past the lease does not end the call at its deadline.
fn through_relays_on_a_manual_clock() -> ClusterOptions {
    let relays = through_relays();
    ClusterOptions {
        timing: Timing {
            heartbeat_interval: HEARTBEAT_THAT_RENEWS,
            lease_ttl: LEASE_OF_AN_OUTAGE,
            ..Timing::default()
        },
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                ..relays.extra.options.clone()
            },
            ..relays.extra.clone()
        },
        ..relays
    }
}

/// Holds the Backend commands of every node, moves the clock past a lease while they are held and releases
/// them: the outage is longer than a lease because the clock says so, and it ends on the release. A node's
/// clock stands still between moves, so the loops that a move wakes are the ones asleep when the commands
/// are held: the Backend probe, the lease heartbeat and the attempt lease reaper are asleep first, so that
/// none of them has a command in flight that the hold keeps from stamping or claiming, and the move wakes
/// each of them into a held command. The freshness window of the readiness lapses once the clock is moved:
/// readiness is read down after the move and before the release. Answers the liveness of the first node,
/// read while its Backend was held.
async fn outage_longer_than_a_lease(
    cluster: &Cluster,
) -> Result<Option<u16>, Box<dyn std::error::Error>> {
    let relays: Vec<&Proxy> = cluster
        .nodes
        .iter()
        .filter_map(|node| node.backend_relay())
        .collect();
    assert_eq!(relays.len(), cluster.nodes.len());
    for label in [
        BACKEND_PROBE_LABEL,
        NODE_LEASE_HEARTBEAT_LABEL,
        &reaper_label(ExpiryKind::AttemptLease).to_string(),
    ] {
        cluster.until_every_node_asleep(label).await?;
    }
    for relay in &relays {
        relay.hold().await;
    }
    until("every node's Backend command held", GRACE, || async {
        relays
            .iter()
            .all(|relay| relay.held_commands() >= 1)
            .then_some(())
    })
    .await?;
    let reached = cluster
        .move_clock(cluster.timing().lease_ttl + Duration::from_secs(1))
        .await?;
    until_every_node_is(cluster, false).await?;
    let alive_while_held = cluster.node(0).live_status().await?;
    for relay in &relays {
        relay.release();
    }
    cluster.until_every_node_read_clock(reached).await?;
    Ok(alive_while_held)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_redis_that_stops_answering_for_longer_than_a_lease_takes_every_nodes_readiness_down_and_back_and_the_cluster_serves_a_new_call_afterwards()
-> Test {
    let cluster = cluster_with(through_relays_on_a_manual_clock()).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let lease_ttl = cluster.timing().lease_ttl;
    let leased_until = cluster
        .redis
        .registrations(Invoices::ISSUE)
        .await?
        .iter()
        .map(|registration| registration.expires_at)
        .max()
        .ok_or("the responder holds no registration")?;

    let alive_while_held = outage_longer_than_a_lease(&cluster).await?;
    until("the registration renewed past its lease", GRACE, || async {
        let listed = cluster.redis.registrations(Invoices::ISSUE).await.ok()?;
        let floor =
            leased_until.saturating_add(u64::try_from(lease_ttl.as_micros()).unwrap_or(u64::MAX));
        renewed(&listed, floor, 1).then_some(())
    })
    .await?;
    until_every_node_is(&cluster, true).await?;
    cluster.until_serving(&caller).await?;
    let served = caller
        .call(issue_call("after-the-outage", LONG_CALL_TIMEOUT)?)
        .await;

    assert_eq!(alive_while_held, Some(200));
    assert_eq!(invoice_of(served)?, invoice_number("after-the-outage"));
    responder.exactly("started after-the-outage", 1).await?;
    Ok(())
}

/// What ends a call after `outage_longer_than_a_lease` is the pass of the attempt lease reaper that the move woke
/// into its held claim: the Backend answers that claim once the relays release it, and the entry it returns is
/// the lapsed attempt. Nothing moves the clock again, so no claim hold passes and no other pass starts; the call
/// ends within the harness's own bound or the behaviour is missing.
#[tokio::test(flavor = "multi_thread")]
async fn an_at_most_once_call_whose_responder_lives_through_an_outage_longer_than_a_lease_ends_responder_lost_once_the_reapers_run_again()
-> Test {
    let cluster = cluster_with(through_relays_on_a_manual_clock()).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-outage-amo");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL_TIMEOUT)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    outage_longer_than_a_lease(&cluster).await?;
    let call_id = handle.call_id();
    let ended = until("the call ended", GRACE, || async {
        let status = recorded(&cluster, 1, call_id).await.ok()?;
        status.outcome.is_some().then_some(status)
    })
    .await;
    responder.release("held").await?;
    let status = ended?;

    assert_eq!(
        triple(outcome_of(&status)?),
        (WireCode::ResponderLost, WireExecuted::Unknown, "")
    );
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_at_least_once_call_whose_responder_lives_through_an_outage_longer_than_a_lease_is_redelivered_once_the_reapers_run_again_and_ends_ok_with_two_attempts()
-> Test {
    let cluster = cluster_with(through_relays_on_a_manual_clock()).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("o-outage-alo");
    let handle = accepted(&caller, create_call(&order, LONG_CALL_TIMEOUT)?).await?;
    let started = format!("started {order}");
    responder
        .event("the first attempt starting", &started, GRACE)
        .await?;

    outage_longer_than_a_lease(&cluster).await?;
    responder.until_count(&started, 2, GRACE).await?;
    responder.release("held").await?;
    let call_id = handle.call_id();
    let ended = until("the call ended", GRACE * 2, || async {
        let status = recorded(&cluster, 1, call_id).await.ok()?;
        status.outcome.is_some().then_some(status)
    })
    .await?;

    let outcome = outcome_of(&ended)?;
    assert_eq!(triple(outcome), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(outcome.attempts, 2);
    Ok(())
}
