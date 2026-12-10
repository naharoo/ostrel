//! Nodes that die between the steps of a call, and reapers that race for the same expiry.

use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_core::reapers::Reapers;
use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::interference::Interventions;
use ostrel_e2e::node_config::Timing;
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::reaper_passes::longest_reaper_wait;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, OutcomeCode as WireCode,
};
use ostrel_sdk::{Executed, OutcomeCode};
use ostrel_testkit::billing_contract::Invoices;

use crate::support::{
    LEASE_TTL, LONG_CALL, LONGEST_CALL, Test, accepted, cluster_serving_contracts, cluster_with,
    failed, invoice_of, issue_call, on_a_manual_clock, options, outcome_of, per_node, recorded,
    summed, triple,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_admitting_node_dies_right_after_accepting_it_runs_once_and_ends_ok() -> Test {
    let mut cluster = cluster_serving_contracts(3).await?;
    let in_front_of_caller = Proxy::start(vec![cluster.data_address(0)]).await?;
    let responder = cluster.responder(1, "warehouse", 4)?;
    let caller = cluster.client_of(&in_front_of_caller.endpoint()).await?;
    cluster.until_serving(&caller).await?;
    let handle = accepted(&caller, issue_call("o-after-accept", LONG_CALL)?).await?;

    cluster.nodes[0].kill().await?;
    in_front_of_caller.point_at(vec![cluster.data_address(2)]);
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number("o-after-accept"));
    responder.exactly("started o-after-accept", 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_queued_on_a_node_that_dies_is_claimed_once_the_responder_has_a_credit_and_ends_ok()
-> Test {
    let mut cluster = cluster_with(ClusterOptions {
        timing: Timing {
            claim_grace: Duration::from_secs(30),
            heartbeat_interval: Duration::from_mins(2),
            lease_ttl: Duration::from_mins(6),
            ..Timing::default()
        },
        ..options(3)
    })
    .await?;
    let in_front_of_caller = Proxy::start(vec![cluster.data_address(0)]).await?;
    let mut responder = cluster.responder(1, "warehouse", 1)?;
    let caller = cluster.client_of(&in_front_of_caller.endpoint()).await?;
    cluster.until_serving(&caller).await?;
    let occupying = Behaviour::Gate("credit".to_owned()).order_id("occupying");
    let occupied = accepted(&caller, issue_call(&occupying, LONG_CALL)?).await?;
    responder
        .event("the credit taken", &format!("started {occupying}"), GRACE)
        .await?;
    let queued = accepted(&caller, issue_call("o-queued", LONG_CALL)?).await?;
    until("the call queued", GRACE, || async {
        let status = recorded(&cluster, 2, queued.call_id()).await.ok()?;
        (status.state() == WireState::Queued).then_some(())
    })
    .await?;

    cluster.nodes[0].kill().await?;
    in_front_of_caller.point_at(vec![cluster.data_address(2)]);
    responder.release("credit").await?;
    let served = bounded("the queued call ending", GRACE * 2, queued.result()).await?;
    let occupying_served = bounded("the first call ending", GRACE, occupied.result()).await?;

    assert_eq!(invoice_of(served)?, invoice_number("o-queued"));
    assert_eq!(invoice_of(occupying_served)?, invoice_number(&occupying));
    responder.exactly("started o-queued", 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn three_nodes_reaping_one_lost_responder_make_one_transition_between_them() -> Test {
    let cluster = cluster_with(on_a_manual_clock(3)).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Hang.order_id("o-reaped");
    let handle = accepted(&caller, issue_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let session = cluster
        .session_serving(Invoices::ISSUE, "warehouse")
        .await?;
    cluster
        .kill_responder(&mut responder, None, &session)
        .await?;
    cluster
        .advance_clock(LEASE_TTL + Duration::from_secs(1))
        .await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;
    let passes_when_ended = per_node(
        &cluster,
        "ostrel_backend_requests_seconds_count",
        &[("method", "claim_expired")],
    )
    .await?;
    let wait = longest_reaper_wait(cluster.timing().reaper_interval);
    let kinds = f64::from(u32::try_from(Reapers::KINDS.len())?);
    for round in 1..=2_u32 {
        cluster.advance_clock(wait).await?;
        until("every node reaping once more", GRACE, || async {
            let passes = per_node(
                &cluster,
                "ostrel_backend_requests_seconds_count",
                &[("method", "claim_expired")],
            )
            .await
            .ok()?;
            passes
                .iter()
                .zip(&passes_when_ended)
                .all(|(now, then)| now - then >= f64::from(round) * kinds)
                .then_some(())
        })
        .await?;
    }

    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::ResponderLost, Executed::Unknown, "")
    );
    let status = recorded(&cluster, 2, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(
        triple(ended),
        (WireCode::ResponderLost, WireExecuted::Unknown, "")
    );
    assert_eq!(ended.attempts, 1);
    assert_eq!(
        summed(
            &cluster,
            "ostrel_reaper_claims_total",
            &[("kind", "attempt_lease")]
        )
        .await?,
        1.0,
        "one node claimed the lease that ran out"
    );
    assert_eq!(
        summed(
            &cluster,
            "ostrel_attempts_total",
            &[("outcome", "RESPONDER_LOST")]
        )
        .await?,
        1.0
    );
    assert_eq!(
        summed(
            &cluster,
            "ostrel_calls_total",
            &[("outcome", "RESPONDER_LOST")]
        )
        .await?,
        1.0
    );
    Ok(())
}

const LEASE_CLAIM_LOST: &str = "held claim_expired:AttemptLease 1";

/// Every node of the cluster loses the answer of the first claim of an id that returns attempt lease entries, and
/// holds back the repeats of that id as never received, until the scenario opens the gate: the claim that takes
/// the entry of the lost responder is applied by the Backend and never read by its node, and the node cannot
/// read it before the gate opens. The clock moves once, past the lease, and never again: the hold of that claim
/// is never passed, and a claim under another id finds the entry hidden, so the call can only end because the
/// node repeats its claim under the same id.
#[tokio::test(flavor = "multi_thread")]
async fn a_reaper_claim_whose_answer_was_lost_is_repeated_and_ends_the_call_with_the_claim_hold_never_passing()
-> Test {
    let mut manual = on_a_manual_clock(2);
    manual.extra.interference = true;
    let cluster = cluster_with(manual).await?;
    let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
    let launches: Vec<String> = cluster
        .nodes
        .iter()
        .map(|node| node.launch_token().to_owned())
        .collect();
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Hang.order_id("o-claim-lost");
    let handle = accepted(&caller, issue_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let session = cluster
        .session_serving(Invoices::ISSUE, "warehouse")
        .await?;
    for launch in &launches {
        interventions.hold_claims(launch, ExpiryKind::AttemptLease)?;
    }

    cluster
        .kill_responder(&mut responder, None, &session)
        .await?;
    cluster
        .advance_clock(LEASE_TTL + Duration::from_secs(1))
        .await?;
    until(
        "a node losing the answer of the attempt lease claim that took the entry",
        GRACE,
        || async {
            for launch in &launches {
                if interventions
                    .acknowledged(launch)
                    .ok()?
                    .iter()
                    .any(|line| line == LEASE_CLAIM_LOST)
                {
                    return Some(());
                }
            }
            None
        },
    )
    .await?;
    let meanwhile = recorded(&cluster, 0, call_id).await?;
    assert_eq!(
        meanwhile.state(),
        WireState::Running,
        "the call runs on while the claim that took its entry cannot be read"
    );

    for launch in &launches {
        interventions.disarm(launch)?;
    }
    cluster
        .advance_clock(longest_reaper_wait(cluster.timing().reaper_interval))
        .await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::ResponderLost, Executed::Unknown, "")
    );
    let status = recorded(&cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(
        triple(ended),
        (WireCode::ResponderLost, WireExecuted::Unknown, "")
    );
    assert_eq!(ended.attempts, 1);
    assert_eq!(
        summed(
            &cluster,
            "ostrel_attempts_total",
            &[("outcome", "RESPONDER_LOST")]
        )
        .await?,
        1.0
    );
    Ok(())
}
