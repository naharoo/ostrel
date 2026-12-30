//! A cluster whose nodes and Backend read a clock the scenario moves.

use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_core::node_lease::LEASE_TTL;
use ostrel_e2e::cluster::{ClusterError, ClusterOptions};
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::node_records::node_id_of;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_sdk::{Executed, OutcomeCode};

use crate::support::{
    TOKENS_OUT_OF_REACH_OF_THE_CLOCK, Test, accepted, cluster_serving_contracts, cluster_with,
    failed, invoice_of, issue_call, options, recorded, triple, until_call_watched,
};

const LONG_DEADLINE: Duration = Duration::from_mins(20);
/// How far short of the deadline the clock stops first: more than any real time the scenario takes (every wait of
/// it is bounded by `GRACE`), so the call is still inside its deadline then.
const SHORT_OF_THE_DEADLINE: Duration = Duration::from_mins(5);
const FIRST_MOVE: Duration = Duration::from_mins(15);
const _: () =
    assert!(FIRST_MOVE.as_secs() + SHORT_OF_THE_DEADLINE.as_secs() == LONG_DEADLINE.as_secs());

fn manual_clock(nodes: usize) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                op_timeout: Some(Duration::from_mins(31)),
                token_ttl: Some(TOKENS_OUT_OF_REACH_OF_THE_CLOCK),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        timing: Timing {
            lease_ttl: Duration::from_hours(3),
            ..Timing::default()
        },
        ..options(nodes)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_admin_token_is_issued_no_later_than_the_time_every_node_has_read_while_a_move_of_the_clock_is_unread()
-> Test {
    let cluster = cluster_with(manual_clock(1)).await?;
    cluster.move_clock_without_telling_the_nodes(Duration::from_hours(1))?;

    let nodes = cluster.admin_get(0, "/nodes").await?;

    assert_eq!(nodes.status, 200, "{:?}", nodes.body);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_with_a_long_deadline_ends_deadline_exceeded_once_the_clock_is_advanced_and_not_before()
-> Test {
    let cluster = cluster_with(manual_clock(3)).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Hang.order_id("slow");
    let handle = accepted(&caller, issue_call(&order, LONG_DEADLINE)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    until_call_watched(&cluster, 0, call_id).await?;
    cluster.advance_clock(FIRST_MOVE).await?;
    cluster
        .until_reapers_passed(ExpiryKind::CallDeadline)
        .await?;
    let before = recorded(&cluster, 0, call_id).await?;
    cluster
        .advance_clock(SHORT_OF_THE_DEADLINE + Duration::from_secs(1))
        .await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(
        before.outcome.as_ref().map(triple),
        None,
        "a call short of its deadline has no outcome after the reaper passed over it twice"
    );
    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::DeadlineExceeded, Executed::Unknown, "")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cluster_that_did_not_ask_for_a_manual_clock_refuses_to_advance_one() -> Test {
    let cluster = cluster_serving_contracts(1).await?;

    let advanced = cluster.advance_clock(Duration::from_secs(60)).await;

    assert!(
        matches!(advanced, Err(ClusterError::NoManualClock)),
        "{advanced:?}"
    );
    Ok(())
}

const CALL_TIMEOUT: Duration = Duration::from_mins(1);

#[tokio::test(flavor = "multi_thread")]
async fn a_call_admitted_right_after_an_advance_longer_than_its_timeout_gets_a_deadline_in_the_new_time_and_ends_ok()
-> Test {
    let cluster = cluster_with(manual_clock(2)).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;

    cluster.advance_clock(CALL_TIMEOUT * 20).await?;
    let handle = accepted(&caller, issue_call("o-after-advance", CALL_TIMEOUT)?).await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number("o-after-advance"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deadline_computed_before_an_advance_expires_right_after_it_and_one_computed_after_it_does_not()
-> Test {
    let cluster = cluster_with(manual_clock(2)).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let held = Behaviour::Hang.order_id("before");
    let before = accepted(&caller, issue_call(&held, CALL_TIMEOUT)?).await?;
    responder
        .event("the handler starting", &format!("started {held}"), GRACE)
        .await?;

    until_call_watched(&cluster, 0, before.call_id()).await?;
    cluster
        .advance_clock(CALL_TIMEOUT + Duration::from_secs(1))
        .await?;
    let after = accepted(&caller, issue_call("o-after", CALL_TIMEOUT)?).await?;
    let expired = bounded("the first call ending", GRACE, before.result()).await?;
    let served = bounded("the second call ending", GRACE, after.result()).await?;

    let failure = failed(expired)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::DeadlineExceeded, Executed::Unknown, "")
    );
    assert_eq!(invoice_of(served)?, invoice_number("o-after"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clock_moved_while_every_node_waits_on_the_backend_is_moved_at_once_and_read_by_every_node_once_the_backend_answers()
-> Test {
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            redis_relay: true,
            ..manual_clock(2).extra
        },
        ..manual_clock(2)
    })
    .await?;
    let relays: Vec<_> = cluster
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

    let by = Duration::from_hours(2);
    let reached = cluster.move_clock(by).await?;
    for relay in &relays {
        relay.release();
    }
    bounded(
        "every node reading the moved clock",
        GRACE,
        cluster.until_every_node_read_clock(reached),
    )
    .await??;

    assert_eq!(reached, by);
    Ok(())
}

const NODE_LOST: &str = "a node stopped heartbeating";

fn nodes_that_logged_the_loss_of(cluster: &ostrel_e2e::cluster::Cluster, lost: &str) -> usize {
    let needle = format!("\"lost_node_id\":\"{lost}\"");
    cluster
        .nodes
        .iter()
        .flat_map(|node| node.logs.lines())
        .filter(|line| line.contains(NODE_LOST) && line.contains(&needle))
        .count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_killed_without_a_drain_has_its_lease_given_up_once_by_the_cluster_when_the_clock_passes_it()
-> Test {
    let mut cluster = cluster_with(manual_clock(3)).await?;
    let lost = node_id_of(&cluster.node(0).metrics().await?).ok_or("the node names no id")?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(2).await?;
    responder.until_ready(GRACE).await?;
    cluster.nodes[0].kill().await?;

    cluster
        .advance_clock_past_a_node_lease(LEASE_TTL + Duration::from_secs(1))
        .await?;
    cluster.until_reapers_passed(ExpiryKind::NodeLease).await?;
    until(
        "a node giving up the lease of the killed node",
        GRACE,
        || async { (nodes_that_logged_the_loss_of(&cluster, &lost) >= 1).then_some(()) },
    )
    .await?;
    cluster.until_reapers_passed(ExpiryKind::NodeLease).await?;
    let handle = accepted(&caller, issue_call("o-after-loss", CALL_TIMEOUT)?).await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(
        nodes_that_logged_the_loss_of(&cluster, &lost),
        1,
        "exactly one surviving node claimed the lease of the node that was killed"
    );
    assert_eq!(invoice_of(completion)?, invoice_number("o-after-loss"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_in_flight_survives_the_lapse_of_the_leases_of_every_node_that_serves_it() -> Test {
    let cluster = cluster_with(manual_clock(3)).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Gate("lapse".to_owned()).order_id("in-flight");
    let handle = accepted(&caller, issue_call(&order, LONG_DEADLINE)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    until_call_watched(&cluster, 0, handle.call_id()).await?;
    cluster
        .advance_clock_past_a_node_lease(LEASE_TTL + Duration::from_secs(1))
        .await?;
    cluster.until_reapers_passed(ExpiryKind::NodeLease).await?;
    responder.release("lapse").await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}
