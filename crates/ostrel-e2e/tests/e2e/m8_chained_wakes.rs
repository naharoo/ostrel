//! The wake a node makes for the registrations of a group, with a registration's claim held open: a wake that
//! reaches a registration whose claim is in flight, the idle registration it is given to instead, and the wake a
//! claim that took a call passes on.
//!
//! One node serves the calls of `Invoices/Issue` for the group `warehouse` and another admits them, both on a manual
//! clock nobody moves, so that no claim tick, no hold of a wake and no poll makes a claim: each claim follows a
//! notification or the chain of a claim before it. A registration's claim is held open by pausing the answer of the
//! claim after the Backend applied it, which the node says.

use std::error::Error;

use ostrel_contract_fixtures::billing_contract::Invoices;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::interference::{CLAIM_ANSWER, Interventions};
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};

use crate::support::{
    LONG_CALL, Test, accepted, cluster_with, invoice_of, issue_call, on_a_manual_clock,
    until_logged, with_tokens_out_of_reach_of_the_clock,
};

const ADMITTING: usize = 0;
const SERVING: usize = 1;

fn serving_on_a_manual_clock() -> ClusterOptions {
    let mut options = with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(2));
    options.extra.interference = true;
    options.extra.log_level = Some("debug".to_owned());
    options
}

/// A node that serves and a node that admits, the interventions on the serving node, and its launch.
struct Rig {
    cluster: Cluster,
    interventions: Interventions,
    launch: String,
    known: Vec<String>,
}

impl Rig {
    async fn start() -> Result<Self, Box<dyn Error>> {
        let cluster = cluster_with(serving_on_a_manual_clock()).await?;
        let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
        let launch = cluster.node(SERVING).launch_token().to_owned();
        Ok(Self {
            cluster,
            interventions,
            launch,
            known: Vec::new(),
        })
    }

    /// Starts a responder of one credit on the serving node, and answers once its registration is held and the
    /// node's queue watch of it is open, so that a wake reaches it.
    async fn responder_ready(&mut self) -> Result<ResponderProcess, Box<dyn Error>> {
        let responder = self.cluster.responder(SERVING, "warehouse", 1)?;
        let known = &self.known;
        let reg_id = until("the registration of the new responder", GRACE, || async {
            let listed = self
                .cluster
                .redis
                .registered_ids(Invoices::ISSUE)
                .await
                .ok()?;
            listed.into_iter().find(|id| !known.contains(id))
        })
        .await?;
        until_logged(
            &self.cluster,
            SERVING,
            "the queue watch of the responder's registration being open on its node",
            "a registration's queue watch is open",
            "reg_id",
            &reg_id,
        )
        .await?;
        self.known.push(reg_id);
        self.cluster
            .until_credits_advertised(Invoices::ISSUE, self.known.len())
            .await?;
        if !self.known.windows(2).all(|pair| pair[0] < pair[1]) {
            return Err(format!(
                "the registrations are not in the order they were made in, which the turn of a wake follows: {:?}",
                self.known
            )
            .into());
        }
        Ok(responder)
    }

    async fn enqueue(&self, order: &str) -> Result<ostrel_sdk::CallHandle, Box<dyn Error>> {
        let caller = self.cluster.client(ADMITTING).await?;
        accepted(&caller, issue_call(order, LONG_CALL)?).await
    }
}

fn held_order(tag: &str) -> String {
    Behaviour::Gate("held".to_owned()).order_id(tag)
}

async fn ends_with_its_invoice(
    handle: ostrel_sdk::CallHandle,
    order: &str,
) -> Result<(), Box<dyn Error>> {
    let completion = bounded("a call ending", GRACE, handle.result()).await?;
    assert_eq!(invoice_of(completion)?, invoice_number(order));
    Ok(())
}

/// The mutation that fails it: a wake that finds the registration's claim in flight is not kept for the claim
/// that follows it (the `again` of the phase), so the call, queued after the claim the Backend applied, waits for a
/// tick of the clock nobody moves.
#[tokio::test(flavor = "multi_thread")]
async fn a_wake_that_reaches_a_registration_whose_claim_is_in_flight_is_answered_by_another_claim_once_it_ends()
-> Test {
    let mut rig = Rig::start().await?;
    let held = rig.interventions.pause_next(&rig.launch, CLAIM_ANSWER)?;
    rig.interventions.report_enqueued(&rig.launch)?;
    let mut only = rig.responder_ready().await?;
    rig.interventions
        .until_acknowledged(&rig.launch, &held)
        .await?;
    let order = held_order("o-in-flight");

    let handle = rig.enqueue(&order).await?;
    rig.interventions
        .until_acknowledged_times(&rig.launch, "reached Enqueued", 1)
        .await?;
    rig.interventions.release_pause(&rig.launch, &held)?;
    only.event("the call starting", &format!("started {order}"), GRACE)
        .await?;
    only.release("held").await?;

    ends_with_its_invoice(handle, &order).await?;
    only.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

/// The mutation that fails it: a wake goes to the first registration of the turn whatever it is doing, so the
/// registration whose claim is in flight keeps it and the idle one is never woken.
#[tokio::test(flavor = "multi_thread")]
async fn a_wake_goes_to_an_idle_registration_of_the_group_and_not_to_the_busy_one_the_turn_reaches_first()
-> Test {
    let mut rig = Rig::start().await?;
    let held = rig.interventions.pause_next(&rig.launch, CLAIM_ANSWER)?;
    rig.interventions.report_enqueued(&rig.launch)?;
    let mut busy = rig.responder_ready().await?;
    rig.interventions
        .until_acknowledged(&rig.launch, &held)
        .await?;
    let mut idle = rig.responder_ready().await?;
    let order = held_order("o-idle-preferred");

    let handle = rig.enqueue(&order).await?;
    idle.event(
        "the call starting on the idle registration while the other one's claim is in flight",
        &format!("started {order}"),
        GRACE,
    )
    .await?;
    rig.interventions.release_pause(&rig.launch, &held)?;
    idle.release("held").await?;

    ends_with_its_invoice(handle, &order).await?;
    idle.exactly(&format!("started {order}"), 1).await?;
    busy.exactly(&format!("started {order}"), 0).await?;
    busy.release("held").await?;
    Ok(())
}

/// The mutation that fails it: a claim that took a call does not wake the next registration of its group, so the
/// one wake the node gets reaches one registration only and the second call waits for a tick that never comes.
#[tokio::test(flavor = "multi_thread")]
async fn a_claim_that_took_a_call_passes_the_wake_on_so_that_one_wake_serves_two_calls_two_registrations_can_take()
-> Test {
    let mut rig = Rig::start().await?;
    let mut first = rig.responder_ready().await?;
    let mut second = rig.responder_ready().await?;
    rig.interventions
        .drop_notifications(&rig.launch, "Enqueued")?;
    let orders = [held_order("o-chain-1"), held_order("o-chain-2")];
    let mut handles = Vec::new();
    for order in &orders {
        handles.push(rig.enqueue(order).await?);
    }
    rig.interventions
        .until_acknowledged_times(&rig.launch, "dropped Enqueued", orders.len())
        .await?;
    rig.interventions.disarm(&rig.launch)?;
    rig.interventions.report_enqueued(&rig.launch)?;
    let third = Behaviour::Answer.order_id("o-chain-3");

    let last = rig.enqueue(&third).await?;
    for order in &orders {
        let started = format!("started {order}");
        tokio::select! {
            result = first.event("the call starting on the first registration", &started, GRACE) => result?,
            result = second.event("the call starting on the second registration", &started, GRACE) => result?,
        }
    }
    first.release("held").await?;
    second.release("held").await?;
    for (handle, order) in handles.into_iter().zip(&orders) {
        ends_with_its_invoice(handle, order).await?;
    }
    ends_with_its_invoice(last, &third).await?;
    Ok(())
}
