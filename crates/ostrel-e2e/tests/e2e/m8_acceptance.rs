//! Acceptance of same-node locality: a call admitted on the node that serves its group is dispatched and claimed
//! in one Backend step, a call that has no such seat takes the plain path, a combined step never jumps a call
//! that waits, and a call dispatched locally is a call like any other: attachable, deduplicated, counted by its
//! quotas, cancellable, listed, and surviving the death of its node or of its Responder.

use std::error::Error;

use ostrel_contract_fixtures::billing_contract::Invoices;
use ostrel_contract_fixtures::example_contract::Orders;
use ostrel_e2e::cluster::{CLAIMS_SETTLED, ClaimsSettled, Cluster};
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::interference::Interventions;
use ostrel_e2e::metrics;
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::raw_client::RawStream;
use ostrel_e2e::session_fence::Dead;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CancelRequest, Executed as WireExecuted, InvokeClientFrame, InvokeServerFrame,
    OutcomeCode as WireCode, cancel_request,
};
use ostrel_sdk::Completion;
use serde_json::json;

use crate::quotas::{
    CALL_TIMEOUT, CREATE, WHOLE, ended, ok, quota_options, slots_quota, throttled,
};
use crate::support::{
    LONG_CALL, LONGEST_CALL, Test, accepted, accepted_call_id, attach_header_frame,
    cluster_claiming_only_when_asked, cluster_serving_contracts, cluster_with, create_call,
    final_of, invoice_of, issue_call, issue_header_frame, on_a_manual_clock, outcome_of, recorded,
    summed, triple, until_call_watched, with_tokens_out_of_reach_of_the_clock,
};
use ostrel_e2e::retry_wait::Wait;

/// The node that admits and the node that serves, in the scenarios that have both.
const ADMITTING: usize = 0;
const SERVING: usize = 1;

/// What `node` counted of the calls it dispatched for `op`: those it claimed in the combined step and those it
/// queued.
async fn dispatched(
    cluster: &Cluster,
    node: usize,
    op: &str,
) -> Result<(f64, f64), Box<dyn Error>> {
    let samples = metrics::parse(&cluster.node(node).metrics().await?);
    let op = [("op", op)];
    Ok((
        metrics::sum(&samples, "ostrel_dispatch_local_total", &op),
        metrics::sum(&samples, "ostrel_dispatch_remote_total", &op),
    ))
}

/// How many times `node` asked its Backend for `method`.
async fn backend_requests(
    cluster: &Cluster,
    node: usize,
    method: &str,
) -> Result<f64, Box<dyn Error>> {
    let samples = metrics::parse(&cluster.node(node).metrics().await?);
    Ok(metrics::sum(
        &samples,
        "ostrel_backend_requests_seconds_count",
        &[("method", method)],
    ))
}

/// Waits until `node` has counted `total` dispatches of `op` in all, whichever way, and answers the counts.
async fn until_dispatched(
    cluster: &Cluster,
    node: usize,
    op: &str,
    total: f64,
) -> Result<(f64, f64), Box<dyn Error>> {
    Ok(until("the node counting the dispatch", GRACE, || async {
        let (local, remote) = dispatched(cluster, node, op).await.ok()?;
        ((local + remote - total).abs() < f64::EPSILON).then_some((local, remote))
    })
    .await?)
}

/// A Responder of two credits on the serving node, whose seat holds both, and the caller of that node.
async fn serving_node_with_its_caller(
    cluster: &Cluster,
) -> Result<
    (
        ostrel_e2e::responder_process::ResponderProcess,
        ostrel_sdk::Client,
    ),
    Box<dyn Error>,
> {
    let responder = cluster.responder(SERVING, "warehouse", 2)?;
    let caller = cluster.client(SERVING).await?;
    responder.until_ready(GRACE).await?;
    cluster.until_credits_advertised(Invoices::ISSUE, 1).await?;
    cluster
        .until_claims_settled(SERVING, Invoices::ISSUE, 2, &ClaimsSettled::default())
        .await?;
    Ok((responder, caller))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_admitted_on_the_node_of_a_registration_with_credits_is_dispatched_and_claimed_in_one_backend_step_and_served_by_its_local_session()
-> Test {
    let cluster = cluster_claiming_only_when_asked(2).await?;
    let (responder, caller) = serving_node_with_its_caller(&cluster).await?;

    let handle = accepted(&caller, issue_call("o-one-step", LONG_CALL)?).await?;
    let call_id = handle.call_id();
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number("o-one-step"));
    responder.exactly("started o-one-step", 1).await?;
    assert_eq!(
        dispatched(&cluster, SERVING, Invoices::ISSUE).await?,
        (1.0, 0.0)
    );
    assert_eq!(
        dispatched(&cluster, ADMITTING, Invoices::ISSUE).await?,
        (0.0, 0.0)
    );
    assert_eq!(
        backend_requests(&cluster, SERVING, "dispatch_and_claim").await?,
        1.0,
        "the one call was dispatched by the combined step"
    );
    assert_eq!(
        backend_requests(&cluster, SERVING, "dispatch").await?,
        0.0,
        "no plain dispatch was asked of the Backend"
    );
    let status = recorded(&cluster, ADMITTING, call_id).await?;
    let outcome = outcome_of(&status)?;
    assert_eq!(triple(outcome), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(outcome.attempts, 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_weight_at_zero_and_no_registration_on_the_admitting_node_the_call_is_queued_and_claimed_as_ever()
-> Test {
    let cluster = cluster_serving_contracts(2).await?;
    let responder = cluster.responder(SERVING, "warehouse", 2)?;
    let caller = cluster.client(ADMITTING).await?;
    responder.until_ready(GRACE).await?;
    cluster.until_credits_advertised(Invoices::ISSUE, 1).await?;

    let handle = accepted(&caller, issue_call("o-plain", LONG_CALL)?).await?;
    let call_id = handle.call_id();
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number("o-plain"));
    responder.exactly("started o-plain", 1).await?;
    assert_eq!(
        dispatched(&cluster, ADMITTING, Invoices::ISSUE).await?,
        (0.0, 1.0)
    );
    assert_eq!(
        dispatched(&cluster, SERVING, Invoices::ISSUE).await?,
        (0.0, 0.0)
    );
    assert_eq!(
        backend_requests(&cluster, ADMITTING, "dispatch").await?,
        1.0
    );
    assert_eq!(
        backend_requests(&cluster, ADMITTING, "dispatch_and_claim").await?,
        0.0,
        "a node with no seat of its own never asks for the combined step"
    );
    assert_eq!(
        backend_requests(&cluster, SERVING, "dispatch_and_claim").await?,
        0.0
    );
    let status = recorded(&cluster, SERVING, call_id).await?;
    let outcome = outcome_of(&status)?;
    assert_eq!(triple(outcome), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(outcome.attempts, 1);
    Ok(())
}

/// Waits until every registration of the responders of `node` is idle among the node's wakes, so that no claim of
/// its own is in flight or owed when a call is queued.
async fn until_every_registration_is_idle(cluster: &Cluster, node: usize) -> Test {
    for op in [Invoices::ISSUE, Orders::CREATE] {
        for reg_id in cluster.redis.registered_ids(op).await? {
            until("the registration being idle", GRACE, || async {
                (cluster
                    .node(node)
                    .logs
                    .times_said(CLAIMS_SETTLED, "reg_id", &reg_id)
                    >= 1)
                    .then_some(())
            })
            .await?;
        }
    }
    Ok(())
}

/// The serving node is not told that the older call was queued, so its registration stays idle with its credit
/// free and its seat can take the later call: the combined step of the later call meets the older call in the
/// queue and degrades, and the notification of that plain dispatch wakes the registration, which claims the
/// queue and takes the older call first. With the precondition gone, the later call is claimed in the step and
/// the responder starts it first.
#[tokio::test(flavor = "multi_thread")]
async fn a_later_call_of_a_node_with_a_free_seat_does_not_jump_an_older_call_waiting_in_the_queue()
-> Test {
    let mut manual = with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(2));
    manual.extra.interference = true;
    manual.extra.log_level = Some("debug".to_owned());
    let cluster = cluster_with(manual).await?;
    let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
    let launch = cluster.node(SERVING).launch_token().to_owned();
    let mut responder = cluster.responder(SERVING, "warehouse", 1)?;
    let admitting = cluster.client(ADMITTING).await?;
    let serving = cluster.client(SERVING).await?;
    responder.until_ready(GRACE).await?;
    cluster.until_credits_advertised(Invoices::ISSUE, 1).await?;
    until_every_registration_is_idle(&cluster, SERVING).await?;
    interventions.drop_notifications(&launch, "Enqueued")?;
    let older = Behaviour::Gate("older".to_owned()).order_id("o-older");
    let later = Behaviour::Gate("later".to_owned()).order_id("o-later");

    let first = accepted(&admitting, issue_call(&older, LONG_CALL)?).await?;
    interventions
        .until_acknowledged_times(&launch, "dropped Enqueued", 1)
        .await?;
    interventions.disarm(&launch)?;
    let second = accepted(&serving, issue_call(&later, LONG_CALL)?).await?;
    let counted = until_dispatched(&cluster, SERVING, Invoices::ISSUE, 1.0).await?;
    responder
        .event(
            "the older call starting",
            &format!("started {older}"),
            GRACE,
        )
        .await?;
    responder.exactly(&format!("started {later}"), 0).await?;
    responder.release("older").await?;
    responder
        .event(
            "the later call starting",
            &format!("started {later}"),
            GRACE,
        )
        .await?;
    responder.release("later").await?;
    let older_done = bounded("the older call ending", GRACE, first.result()).await?;
    let later_done = bounded("the later call ending", GRACE, second.result()).await?;

    assert_eq!(
        counted,
        (0.0, 1.0),
        "the later call was queued, its combined step having degraded to the plain dispatch"
    );
    assert_eq!(
        backend_requests(&cluster, SERVING, "dispatch_and_claim").await?,
        1.0
    );
    assert_eq!(backend_requests(&cluster, SERVING, "dispatch").await?, 0.0);
    assert_eq!(invoice_of(older_done)?, invoice_number(&older));
    assert_eq!(invoice_of(later_done)?, invoice_number(&later));
    Ok(())
}

/// A call of `Orders/Create` that holds the one handler gate `held`, dispatched locally to the Responder of the
/// serving node, with its caller on that node. `cluster` claims only when asked.
struct Held {
    cluster: Cluster,
    responder: ostrel_e2e::responder_process::ResponderProcess,
    caller: ostrel_sdk::Client,
    handle: ostrel_sdk::CallHandle,
    order: String,
}

async fn held_locally(tag: &str, cluster: Cluster) -> Result<Held, Box<dyn Error>> {
    let responder = cluster.responder(SERVING, "warehouse", 2)?;
    let caller = cluster.client(SERVING).await?;
    responder.until_ready(GRACE).await?;
    cluster.until_credits_advertised(Orders::CREATE, 1).await?;
    cluster
        .until_claims_settled(SERVING, Orders::CREATE, 2, &ClaimsSettled::default())
        .await?;
    let order = Behaviour::Gate("held".to_owned()).order_id(tag);
    let handle = accepted(&caller, create_call(&order, LONG_CALL)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    assert_eq!(
        until_dispatched(&cluster, SERVING, Orders::CREATE, 1.0).await?,
        (1.0, 0.0),
        "the call was dispatched locally"
    );
    Ok(Held {
        cluster,
        responder,
        caller,
        handle,
        order,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_dispatched_locally_is_attached_by_its_id_from_the_other_node_and_listed_by_the_admin_api()
-> Test {
    let mut held =
        held_locally("attach-listed", cluster_claiming_only_when_asked(2).await?).await?;
    let call_id = held.handle.call_id();
    let listed = held
        .cluster
        .admin_get(ADMITTING, "/calls?state=RUNNING")
        .await?;
    let mut attaching = held.cluster.raw_client(ADMITTING).await?.attach();
    attaching.send(attach_header_frame(call_id)).await?;

    held.responder.release("held").await?;
    let attached = final_of(&mut attaching).await?;
    let completion = bounded("the call ending", GRACE, held.handle.result()).await?;

    assert_eq!(listed.status, 200, "{:?}", listed.body);
    let calls = listed.body["items"].as_array().cloned().unwrap_or_default();
    assert!(
        calls
            .iter()
            .any(|item| item["callId"] == json!(call_id.to_string())),
        "the running call is listed: {calls:?}"
    );
    assert_eq!(
        triple(attached.outcome.as_ref().ok_or("no outcome")?).0,
        WireCode::Ok
    );
    assert!(matches!(completion, Completion::Response(_)));
    held.responder
        .exactly(&format!("started {}", held.order), 1)
        .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_of_a_call_dispatched_locally_sent_through_the_other_node_attaches_to_it_and_runs_nothing()
-> Test {
    let mut held = held_locally("deduplicated", cluster_claiming_only_when_asked(2).await?).await?;
    let other = held.cluster.client(ADMITTING).await?;

    let duplicate = accepted(&other, create_call(&held.order, LONG_CALL)?).await?;
    let (original_id, duplicate_id) = (held.handle.call_id(), duplicate.call_id());
    held.responder.release("held").await?;
    let first_done = bounded("the original ending", GRACE, held.handle.result()).await?;
    let second_done = bounded("the duplicate ending", GRACE, duplicate.result()).await?;

    assert_eq!(duplicate_id, original_id);
    assert!(matches!(first_done, Completion::Response(_)));
    assert!(matches!(second_done, Completion::Response(_)));
    held.responder
        .exactly(&format!("started {}", held.order), 1)
        .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_dispatched_locally_holds_the_concurrency_slot_of_its_quota_until_it_ends() -> Test {
    let cluster = cluster_with(
        quota_options(
            2,
            &slots_quota("create-slots", CREATE, 1),
            ConfigOptions::default(),
        )
        .claiming_only_when_asked(),
    )
    .await?;
    let mut held = held_locally("slot-held", cluster).await?;

    let refused = ended(
        &held.caller,
        create_call(&Behaviour::Answer.order_id("slot-refused"), CALL_TIMEOUT)?,
        WHOLE,
    )
    .await?;
    let call_id = held.handle.call_id();
    held.responder.release("held").await?;
    let first_done = bounded("the call ending", GRACE, held.handle.result()).await?;
    until("the call ended in the record", GRACE, || async {
        let status = recorded(&held.cluster, SERVING, call_id).await.ok()?;
        status.outcome.is_some().then_some(())
    })
    .await?;
    let after = ended(
        &held.caller,
        create_call(&Behaviour::Answer.order_id("slot-free"), CALL_TIMEOUT)?,
        WHOLE,
    )
    .await?;

    assert_eq!(refused, throttled(Wait::Zero));
    assert!(matches!(first_done, Completion::Response(_)));
    assert_eq!(after, ok());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_dispatched_locally_is_cancelled_through_the_other_node_and_ends_cancelled() -> Test
{
    let cluster = cluster_claiming_only_when_asked(2).await?;
    let mut responder = cluster.responder(SERVING, "warehouse", 2)?;
    responder.until_ready(GRACE).await?;
    cluster.until_credits_advertised(Invoices::ISSUE, 1).await?;
    cluster
        .until_claims_settled(SERVING, Invoices::ISSUE, 2, &ClaimsSettled::default())
        .await?;
    let order = Behaviour::AfterCancelled("never".to_owned()).order_id("cancelled-locally");
    let raw = cluster.raw_client(SERVING).await?;
    let mut call: RawStream<InvokeClientFrame, InvokeServerFrame> = raw.invoke();
    call.send(issue_header_frame(&order)).await?;
    let call_id: CallId = accepted_call_id(&mut call).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    assert_eq!(
        until_dispatched(&cluster, SERVING, Invoices::ISSUE, 1.0).await?,
        (1.0, 0.0)
    );

    cluster
        .raw_client(ADMITTING)
        .await?
        .cancel(CancelRequest {
            selector: Some(cancel_request::Selector::CallId(call_id.to_string())),
            reason: "done with it".to_owned(),
            on_behalf_of: String::new(),
        })
        .await?;
    responder
        .event(
            "the handler seeing the cancel",
            &format!("cancelled {order}"),
            GRACE,
        )
        .await?;
    let done = final_of(&mut call).await?;

    assert_eq!(
        triple(done.outcome.as_ref().ok_or("no outcome")?),
        (WireCode::Cancelled, WireExecuted::Unknown, "")
    );
    responder.release("never").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_dispatched_locally_survives_the_death_of_its_node_and_ends_ok_through_another()
-> Test {
    let mut cluster = cluster_claiming_only_when_asked(3).await?;
    let in_front_of_caller = Proxy::start(vec![cluster.data_address(SERVING)]).await?;
    let in_front_of_responder = Proxy::start(vec![cluster.data_address(SERVING)]).await?;
    let mut responder = cluster.responder_at(&in_front_of_responder.endpoint(), "warehouse", 4)?;
    let caller = cluster.client_of(&in_front_of_caller.endpoint()).await?;
    responder.until_ready(GRACE).await?;
    cluster.until_credits_advertised(Invoices::ISSUE, 1).await?;
    cluster
        .until_claims_settled(SERVING, Invoices::ISSUE, 4, &ClaimsSettled::default())
        .await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("node-killed");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    assert_eq!(
        until_dispatched(&cluster, SERVING, Invoices::ISSUE, 1.0).await?,
        (1.0, 0.0),
        "the call was dispatched locally"
    );

    cluster.nodes[SERVING].kill().await?;
    in_front_of_caller.point_at(vec![cluster.data_address(2)]);
    in_front_of_responder.point_at(vec![cluster.data_address(2)]);
    responder.release("held").await?;
    let completion = bounded("the result", GRACE * 3, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    responder.exactly(&format!("started {order}"), 1).await?;
    let status = recorded(&cluster, 2, call_id).await?;
    let outcome = outcome_of(&status)?;
    assert_eq!(triple(outcome), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(outcome.attempts, 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_dispatched_locally_to_a_responder_that_is_killed_is_redelivered_by_the_lease_and_ends_ok_with_two_attempts()
-> Test {
    let mut options = with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(1));
    options.extra.log_level = Some("debug".to_owned());
    let cluster = cluster_with(options).await?;
    let mut lost = cluster.responder(0, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    lost.until_ready(GRACE).await?;
    cluster.until_credits_advertised(Orders::CREATE, 1).await?;
    cluster
        .until_claims_settled(0, Orders::CREATE, 1, &ClaimsSettled::default())
        .await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("local-redelivered");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    let started = format!("started {order}");
    lost.event("the first attempt starting", &started, GRACE)
        .await?;
    assert_eq!(
        until_dispatched(&cluster, 0, Orders::CREATE, 1.0).await?,
        (1.0, 0.0),
        "the first attempt was claimed in the combined step"
    );
    let session = cluster.session_serving(Orders::CREATE, "warehouse").await?;
    let mut standby = cluster.responder(0, "warehouse", 1)?;
    standby.until_ready(GRACE).await?;
    until_call_watched(&cluster, 0, call_id).await?;
    let killed = cluster.kill_responder(&mut lost, None, &session).await?;
    let call = call_id.to_string();
    cluster
        .advance_clock_past_the_lease(Orders::CREATE, 1, &[Dead::new(&killed, &call)])
        .await?;
    standby
        .event("the redelivered attempt starting", &started, GRACE)
        .await?;
    standby.release("held").await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert!(matches!(completion, Completion::Response(_)));
    let status = recorded(&cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, 2);
    lost.exactly(&started, 1).await?;
    standby.exactly(&started, 1).await?;
    assert_eq!(
        summed(&cluster, "ostrel_retries_total", &[]).await?,
        0.0,
        "a redelivery waits for no backoff"
    );
    Ok(())
}
