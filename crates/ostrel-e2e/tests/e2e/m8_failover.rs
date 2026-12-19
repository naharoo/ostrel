//! The one more read a node makes when a read of a party fails, end to end: a node whose only connection to the
//! primary a failover replaced answers the first read it is asked, which the node made twice.
//!
//! The harness of `failover_reads` has a pool of several slots and probes a node whose background loops
//! may already have replaced its connections. Here the pool is one slot and the loops of the node that use the
//! Backend sleep on a manual clock nobody moves, so the first read after the failover is the first command the
//! node sends on that slot, and what answers it is the repeat.
//!
//! The call whose result the replica never got is the call as the promoted replica has it, running with no result;
//! the lease of its attempt, which the manual clock ends, ends it as lost, or has it redelivered where the op
//! retries.

use ostrel_backend::types::ExpiryKind;
use ostrel_contract_fixtures::billing_contract::Invoices;
use ostrel_contract_fixtures::example_contract::Orders;
use ostrel_core::armed_waits::{BACKEND_PROBE_LABEL, NODE_LEASE_HEARTBEAT_LABEL, reaper_label};
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::RetrySpec;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, OutcomeCode as WireCode,
};

use crate::m6_acceptance::{
    Probe, cluster_with_a_replica_from, fail_over_to, probed, read_call,
    until_every_node_reads_the_replica,
};
use crate::support::{
    LONG_CALL, LONGEST_CALL, Test, accepted, create_call, invoice_of, issue_call,
    on_a_manual_clock, outcome_of, retry_policy, retrying, triple, with_contracts,
    with_tokens_out_of_reach_of_the_clock,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_read_of_a_call_on_a_pool_of_one_slot_the_failover_replaced_is_answered_by_the_repeat_and_not_refused()
-> Test {
    let mut cluster_options = with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(1));
    cluster_options.extra.redis_pool_size = Some(1);
    let cluster = with_contracts(Cluster::start_behind_sentinels(cluster_options).await?).await?;
    let replica = cluster.replica.as_ref().ok_or("a replica")?;
    let sentinels = cluster.sentinels.as_ref().ok_or("Sentinels")?;
    let clients = [cluster.client(0).await?];
    let order = Behaviour::Answer.order_id("kept-through-the-failover");
    let handle = accepted(&clients[0], issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    handle.detach().await;
    cluster.redis.until_replicated(GRACE).await?;

    sentinels.start_failover().await?;
    sentinels
        .until_primary_is(replica.bridge_address().await?, GRACE * 3)
        .await?;
    cluster.redis.until_a_replica(GRACE * 3).await?;
    for kind in ExpiryKind::ALL {
        cluster
            .until_asleep(0, &reaper_label(kind).to_string())
            .await?;
    }
    for label in [NODE_LEASE_HEARTBEAT_LABEL, BACKEND_PROBE_LABEL] {
        cluster.until_asleep(0, label).await?;
    }

    let first = probed(&cluster, &clients, 0, call_id, Probe::GetCall, 0).await?;

    assert_eq!(first, None, "the read the node repeated was refused");
    Ok(())
}

/// A call whose result the replica never got, after the failover: the cluster's Redis is the promoted replica, the
/// caller was told the result, and every node reads the call as the replica has it.
struct Unreplicated {
    cluster: Cluster,
    responder: ostrel_e2e::responder_process::ResponderProcess,
    caller: ostrel_sdk::Client,
    told: ostrel_sdk::Completion,
    on_the_primary: ostrel_gateway_proto::ostrel::gateway::v1::CallStatus,
    as_the_replica_has_it: Vec<ostrel_gateway_proto::ostrel::gateway::v1::CallStatus>,
    call_id: ostrel_gateway_proto::identifiers::CallId,
    order: String,
}

/// Runs `call` of the order `order` through a replica cluster of `options`, cuts the replica's link after the claim,
/// lets the handler answer, kills the primary and promotes the replica.
async fn failed_over_before_the_result_was_replicated(
    options: ClusterOptions,
    order: &str,
    call: impl FnOnce(&str) -> Result<ostrel_sdk::Call, Box<dyn std::error::Error>>,
) -> Result<Unreplicated, Box<dyn std::error::Error>> {
    let (mut cluster, replica) = cluster_with_a_replica_from(options, None).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let handle = accepted(&caller, call(order)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    cluster.redis.until_replicated(GRACE).await?;
    replica.until_cut_off(&cluster.redis, GRACE).await?;
    responder.release("held").await?;
    let told = bounded("the caller told the result", GRACE, handle.result()).await?;
    let on_the_primary = read_call(&cluster, 0, call_id)
        .await?
        .map_err(|status| format!("the call was not read from the primary: {status:?}"))?;

    fail_over_to(&cluster, &replica).await?;
    until_every_node_reads_the_replica(&cluster, call_id, GRACE).await?;
    let mut as_the_replica_has_it = Vec::new();
    for node in 0..cluster.nodes.len() {
        as_the_replica_has_it.push(
            read_call(&cluster, node, call_id)
                .await?
                .map_err(|status| format!("the call was not read from the replica: {status:?}"))?,
        );
    }
    cluster.redis = replica;
    Ok(Unreplicated {
        cluster,
        responder,
        caller,
        told,
        on_the_primary,
        as_the_replica_has_it,
        call_id,
        order: order.to_owned(),
    })
}

async fn until_the_responder_registered(cluster: &Cluster, op: &str) -> Test {
    until(
        "the responder registered on the promoted replica",
        GRACE * 3,
        || async {
            let sessions = cluster.redis.registered_sessions(op).await.ok()?;
            (!sessions.is_empty()).then_some(())
        },
    )
    .await?;
    Ok(())
}

fn running_with_no_result(reads: &[ostrel_gateway_proto::ostrel::gateway::v1::CallStatus]) {
    for read in reads {
        assert_eq!(
            (read.state(), read.outcome.clone(), read.payload.clone()),
            (WireState::Running, None, Vec::new()),
            "the replica holds the call as it was when the link was cut: running, with no result"
        );
    }
}

/// The call the promoted replica holds is the call as it was when its link was cut, and the lease of its attempt
/// ends it: the caller was told the result, the Backend ends the attempt the replica still holds as lost, and the
/// handler is not started again.
///
/// The control that fails it: the replica's link is left up, so the result reaches the replica before the primary
/// is lost, and the call the promoted replica holds is completed. The lease of the attempt is the manual clock's
/// to end; a node that never claims the lapsed attempt leaves the call running past the bound of the wait.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_result_the_replica_never_got_is_the_running_call_it_holds_and_not_the_result_the_caller_was_told()
-> Test {
    let Unreplicated {
        cluster,
        responder,
        caller,
        told,
        on_the_primary,
        as_the_replica_has_it,
        call_id,
        order,
    } = Box::pin(failed_over_before_the_result_was_replicated(
        with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(2)),
        &Behaviour::Gate("held".to_owned()).order_id("replicated-in-part"),
        |order| issue_call(order, LONGEST_CALL),
    ))
    .await?;
    let after = Behaviour::Answer.order_id("after-the-partial-failover");
    let next = accepted(&caller, issue_call(&after, LONG_CALL)?).await?;
    let next = bounded(
        "the call after the failover ending",
        GRACE * 3,
        next.result(),
    )
    .await?;

    assert_eq!(invoice_of(told)?, invoice_number(&order));
    assert_eq!(on_the_primary.state(), WireState::Completed);
    running_with_no_result(&as_the_replica_has_it);
    assert_eq!(invoice_of(next)?, invoice_number(&after));

    until_the_responder_registered(&cluster, Invoices::ISSUE).await?;
    cluster
        .advance_clock_past_the_lease(Invoices::ISSUE, 1, &[])
        .await?;
    cluster
        .until_reapers_passed(ExpiryKind::AttemptLease)
        .await?;
    for node in 0..cluster.nodes.len() {
        let ended = read_call(&cluster, node, call_id)
            .await?
            .map_err(|status| format!("the call was not read after its lease ended: {status:?}"))?;
        assert_eq!(ended.state(), WireState::Completed, "node {node}");
        let outcome = outcome_of(&ended)?;
        assert_eq!(
            triple(outcome),
            (WireCode::ResponderLost, WireExecuted::Unknown, ""),
            "node {node}: the attempt the replica held ends as lost when its lease runs out"
        );
        assert_eq!(outcome.attempts, 1, "node {node}");
    }
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

/// The mutation that fails it: a lost attempt of an op that retries ends `RESPONDER_LOST` where the retry policy
/// redelivers it, so the handler is never started a second time.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_result_the_replica_never_got_is_redelivered_when_its_attempt_lease_runs_out_on_an_op_that_retries()
-> Test {
    let retry = RetrySpec {
        prefer_different_responder: Some(false),
        ..retry_policy()
    };
    let Unreplicated {
        cluster,
        mut responder,
        call_id,
        order,
        as_the_replica_has_it,
        ..
    } = Box::pin(failed_over_before_the_result_was_replicated(
        with_tokens_out_of_reach_of_the_clock(retrying(2, retry)),
        &Behaviour::Gate("held".to_owned()).order_id("replicated-in-part-retried"),
        |order| create_call(order, LONGEST_CALL),
    ))
    .await?;
    running_with_no_result(&as_the_replica_has_it);
    let started = format!("started {order}");

    until_the_responder_registered(&cluster, Orders::CREATE).await?;
    cluster
        .advance_clock_past_the_lease(Orders::CREATE, 1, &[])
        .await?;
    cluster
        .until_reapers_passed(ExpiryKind::AttemptLease)
        .await?;
    responder.until_count(&started, 2, GRACE).await?;
    responder.release("held").await?;
    until("the redelivered attempt ending", GRACE, || async {
        let status = read_call(&cluster, 0, call_id).await.ok()?.ok()?;
        (status.state() == WireState::Completed).then_some(status)
    })
    .await
    .map(|ended| {
        assert_eq!(
            ended
                .outcome
                .as_ref()
                .map(|outcome| (triple(outcome), outcome.attempts)),
            Some(((WireCode::Ok, WireExecuted::Yes, ""), 2)),
            "the redelivered attempt is the second and answers"
        );
    })?;

    responder.exactly(&started, 2).await?;
    Ok(())
}
