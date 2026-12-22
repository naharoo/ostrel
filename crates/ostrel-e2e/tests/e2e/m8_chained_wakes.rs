//! The wake a node makes for the registrations of a group, with a registration's claim held open: a wake that
//! reaches a registration whose claim is in flight, the idle registration it is given to instead, and the wake a
//! claim that took a call passes on.
//!
//! One node serves the calls of `Invoices/Issue` for the group `warehouse` and another admits them, both on a manual
//! clock nobody moves, so that no claim tick, no hold of a wake and no poll makes a claim: each claim follows a
//! notification or the chain of a claim before it. A registration's claim is held open by pausing the answer of the
//! claim after the Backend applied it, which the node says. A registration is idle among the node's wakes when the
//! node says that its claim ended with nothing more wanted for it and its queue watch open, which a scenario waits
//! for, for every registration of a responder, before it arms a pause or queues a call: a claim the registration
//! made at its start, or one its queue watch's opening owes it, would otherwise be in flight when the call's wake
//! arrives, and the wake would be given to another registration that is busy, or the pause would hold that claim.

use std::error::Error;

use ostrel_contract_fixtures::billing_contract::Invoices;
use ostrel_contract_fixtures::example_contract::Orders;
use ostrel_e2e::cluster::{CLAIMS_SETTLED, Cluster, ClusterOptions};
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

/// The registrations of one responder: the one of the op the scenarios call and the one of the orders contract it
/// serves beside it, each with a claim of its own at start.
struct Registrations {
    issue: String,
    others: Vec<String>,
}

/// A node that serves and a node that admits, the interventions on the serving node, and its launch.
struct Rig {
    cluster: Cluster,
    interventions: Interventions,
    launch: String,
    known_issue: Vec<String>,
    known_others: Vec<String>,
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
            known_issue: Vec::new(),
            known_others: Vec::new(),
        })
    }

    async fn new_registration(&self, op: &str, known: &[String]) -> Result<String, Box<dyn Error>> {
        Ok(
            until("the registration of the new responder", GRACE, || async {
                let listed = self.cluster.redis.registered_ids(op).await.ok()?;
                listed.into_iter().find(|id| !known.contains(id))
            })
            .await?,
        )
    }

    async fn until_watch_is_open(&self, reg_id: &str) -> Result<(), Box<dyn Error>> {
        until_logged(
            &self.cluster,
            SERVING,
            "the queue watch of the responder's registration being open on its node",
            "a registration's queue watch is open",
            "reg_id",
            reg_id,
        )
        .await
    }

    /// Starts a responder of `credits` credits on the serving node, and answers once its registrations are held,
    /// the node's queue watch of each is open and the Backend lists it, so that a wake reaches it.
    async fn responder_registered(
        &mut self,
        credits: u32,
    ) -> Result<(ResponderProcess, Registrations), Box<dyn Error>> {
        let responder = self.cluster.responder(SERVING, "warehouse", credits)?;
        let issue = self
            .new_registration(Invoices::ISSUE, &self.known_issue)
            .await?;
        let other = self
            .new_registration(Orders::CREATE, &self.known_others)
            .await?;
        self.until_watch_is_open(&issue).await?;
        self.until_watch_is_open(&other).await?;
        self.known_issue.push(issue.clone());
        self.known_others.push(other.clone());
        self.cluster
            .until_credits_advertised(Invoices::ISSUE, self.known_issue.len())
            .await?;
        if !self.known_issue.is_sorted() {
            return Err(format!(
                "the registrations are not in the order they were made in, which the turn of a wake follows: {:?}",
                self.known_issue
            )
            .into());
        }
        Ok((
            responder,
            Registrations {
                issue,
                others: vec![other],
            },
        ))
    }

    /// Waits until the node has said `times` times that the registration is idle among its wakes: its claims ended,
    /// and none is owed.
    async fn until_idle_times(&self, reg_id: &str, times: usize) -> Result<(), Box<dyn Error>> {
        until(
            "the registration's claim ended with nothing more wanted for it and its queue watch open",
            GRACE,
            || async {
                (self
                    .cluster
                    .node(SERVING)
                    .logs
                    .times_said(CLAIMS_SETTLED, "reg_id", reg_id)
                    >= times)
                    .then_some(())
            },
        )
        .await?;
        Ok(())
    }

    /// A responder that is ready as [`Self::responder_registered`] says, with every registration of it idle among
    /// the node's wakes, so that no claim of its own is in flight or owed when a call is queued.
    async fn responder_idle(
        &mut self,
        credits: u32,
    ) -> Result<(ResponderProcess, Registrations), Box<dyn Error>> {
        let (responder, registrations) = self.responder_registered(credits).await?;
        self.until_idle_times(&registrations.issue, 1).await?;
        for other in &registrations.others {
            self.until_idle_times(other, 1).await?;
        }
        Ok((responder, registrations))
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

/// The mutations that fail it: a wake that finds the registration's claim in flight is given to no one (the
/// choice of a registration whose claim is in flight, when none is idle), and a wake given to it is not kept for the
/// claim that follows (the `again` of the phase). Either way the second call waits for a tick of the clock nobody
/// moves.
///
/// The claim that is held is the one the registration makes when its first call ends and its credit comes back:
/// it read the queue before the second call was queued and takes nothing, so no wake that claim passes on serves
/// the second call, and no claim the registration owed itself is in flight beside it.
#[tokio::test(flavor = "multi_thread")]
async fn a_wake_that_reaches_a_registration_whose_claim_is_in_flight_is_answered_by_another_claim_once_it_ends()
-> Test {
    let mut rig = Rig::start().await?;
    rig.interventions.report_enqueued(&rig.launch)?;
    let (mut only, registrations) = rig.responder_idle(1).await?;
    let first = held_order("o-claimed");
    let second = held_order("o-in-flight");
    let first_handle = rig.enqueue(&first).await?;
    only.event(
        "the first call starting",
        &format!("started {first}"),
        GRACE,
    )
    .await?;
    rig.until_idle_times(&registrations.issue, 2).await?;
    let held = rig.interventions.pause_next(&rig.launch, CLAIM_ANSWER)?;
    only.release("held").await?;
    ends_with_its_invoice(first_handle, &first).await?;
    rig.interventions
        .until_acknowledged(&rig.launch, &held)
        .await?;
    // The heartbeat that ran while the first call held the only credit advertised none, and a call that asks for
    // no wait dispatched against none ends `OVERLOADED` without being queued, so no notification follows it.
    rig.cluster
        .until_credits_advertised(Invoices::ISSUE, 1)
        .await?;

    let second_handle = rig.enqueue(&second).await?;
    rig.interventions
        .until_acknowledged_times(&rig.launch, "reached Enqueued", 2)
        .await?;
    rig.interventions.release_pause(&rig.launch, &held)?;
    only.event(
        "the second call starting",
        &format!("started {second}"),
        GRACE,
    )
    .await?;

    ends_with_its_invoice(second_handle, &second).await?;
    only.exactly(&format!("started {first}"), 1).await?;
    only.exactly(&format!("started {second}"), 1).await?;
    Ok(())
}

/// The mutation that fails it: a wake goes to the first registration of the turn whatever it is doing, so the
/// registration whose claim is in flight keeps it and the idle one is never woken.
///
/// The first call goes to the first registration, which takes it and passes the wake on, so that the second
/// registration is the last one woken: the turn of the next wake starts at the first registration again. Its
/// credit comes back when its call ends, and the claim that follows is held, so the registration that is first
/// in the turn is busy and the second is idle when the next call is queued. The second registration has said twice
/// that it is idle: once at its start and once when the wake passed on found nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_wake_goes_to_an_idle_registration_of_the_group_and_not_to_the_busy_one_the_turn_reaches_first()
-> Test {
    let mut rig = Rig::start().await?;
    rig.interventions.report_enqueued(&rig.launch)?;
    let (mut busy, _first_registrations) = rig.responder_idle(2).await?;
    let (mut idle, second_registrations) = rig.responder_idle(1).await?;
    let taken = held_order("o-taken");
    let taken_handle = rig.enqueue(&taken).await?;
    busy.event(
        "the first call starting on the first registration",
        &format!("started {taken}"),
        GRACE,
    )
    .await?;
    rig.until_idle_times(&second_registrations.issue, 2).await?;
    let held = rig.interventions.pause_next(&rig.launch, CLAIM_ANSWER)?;
    busy.release("held").await?;
    ends_with_its_invoice(taken_handle, &taken).await?;
    rig.interventions
        .until_acknowledged(&rig.launch, &held)
        .await?;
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
    Ok(())
}

/// The mutation that fails it: a claim that took a call does not wake the next registration of its group, so the
/// one wake the node gets reaches one registration only and the second call waits for a tick that never comes.
/// Both registrations are idle when the wake arrives, so neither takes a call by a claim it owed itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_claim_that_took_a_call_passes_the_wake_on_so_that_one_wake_serves_two_calls_two_registrations_can_take()
-> Test {
    let mut rig = Rig::start().await?;
    let (mut first, _first_registrations) = rig.responder_idle(1).await?;
    let (mut second, _second_registrations) = rig.responder_idle(1).await?;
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
    rig.interventions
        .until_acknowledged_times(&rig.launch, "reached Enqueued", 1)
        .await?;
    first.release("held").await?;
    second.release("held").await?;
    for (handle, order) in handles.into_iter().zip(&orders) {
        ends_with_its_invoice(handle, order).await?;
    }
    ends_with_its_invoice(last, &third).await?;
    let woken = rig
        .interventions
        .acknowledged(&rig.launch)?
        .iter()
        .filter(|line| line.as_str() == "reached Enqueued")
        .count();
    assert_eq!(
        woken, 1,
        "the node was given one notification, which served both calls"
    );
    Ok(())
}
