//! A call that finds no responder waits for one where its policy lets it, on the clock of the cluster. The wait
//! and the deadline are read on the manual clock, whose reading the real time keeps adding to, so the waits are
//! minutes long and no scenario is within seconds of a bound it asserts.
//!
//! `Orders/Move` is delivered at most once and waits with a node-driven wait; `Orders/Create` is delivered at
//! least once and waits queued, for any group, until the end of its wait.

use std::error::Error;
use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_contract_fixtures::example_contract::{Orders, pb};
use ostrel_contract_fixtures::shipping_contract::{Shipments, pb as shipping};
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::raw_client::{RawClient, RawStream, call_header};
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallHeader, CallState as WireState, Executed as WireExecuted, Final, InvokeClientFrame,
    InvokeServerFrame, OutcomeCode as WireCode, invoke_client_frame,
};
use prost::Message as _;

use crate::support::{
    LEASE_TTL, LONGEST_CALL, Test, accepted_call_id, accepted_frame, cancel_frame,
    cluster_serving_shipping_with, cluster_with, final_of, options, outcome_of, recorded, triple,
    until_call_watched, written,
};

/// How long a call waits for a responder, in a cluster of this module.
const WAIT: Duration = Duration::from_mins(10);
/// How far under the end of the wait the first advance goes.
const UNDER_THE_WAIT: Duration = Duration::from_mins(9);
/// How far the second advance goes, which passes the end of the wait.
const PAST_THE_WAIT: Duration = Duration::from_mins(2);

fn waiting(nodes: usize) -> ClusterOptions {
    waiting_rechecking_every(nodes, None)
}

/// A cluster of this module whose `Wait` entries come due at the end of the wait, or at the recheck interval
/// where one is given and is shorter.
fn waiting_rechecking_every(nodes: usize, recheck: Option<Duration>) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                op_timeout: Some(LONGEST_CALL),
                wait_for_responder: Some(WAIT),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        timing: Timing {
            lease_ttl: LEASE_TTL,
            wait_recheck_interval: recheck,
            ..Timing::default()
        },
        ..options(nodes)
    }
}

struct RawCall {
    _client: RawClient,
    stream: RawStream<InvokeClientFrame, InvokeServerFrame>,
    call_id: CallId,
}

async fn raw_call(
    cluster: &Cluster,
    node: usize,
    header: CallHeader,
) -> Result<RawCall, Box<dyn Error>> {
    let client = cluster.raw_client(node).await?;
    let mut stream = client.invoke();
    stream
        .send(InvokeClientFrame {
            frame: Some(invoke_client_frame::Frame::Header(header)),
        })
        .await?;
    let call_id = accepted_call_id(&mut stream).await?;
    Ok(RawCall {
        _client: client,
        stream,
        call_id,
    })
}

/// An `Orders/Move` of `order_id`, delivered at most once, that gives up `timeout` from now.
async fn move_order(
    cluster: &Cluster,
    node: usize,
    order_id: &str,
    timeout: Duration,
) -> Result<RawCall, Box<dyn Error>> {
    let request = pb::CancelOrderRequest {
        order_id: Behaviour::Answer.order_id(order_id),
    };
    let header = CallHeader {
        timeout: Some(prost_types::Duration::try_from(timeout)?),
        type_name: "acme.orders.v1.CancelOrderRequest".to_owned(),
        ..call_header(Orders::MOVE, request.encode_to_vec())
    };
    raw_call(cluster, node, header).await
}

/// An `Orders/Create` of `order_id`, delivered at least once, that behaves as the order id scripts.
async fn create(
    cluster: &Cluster,
    node: usize,
    order_id: &str,
    timeout: Duration,
) -> Result<RawCall, Box<dyn Error>> {
    let request = pb::CreateOrderRequest {
        order_id: order_id.to_owned(),
        sku: "A-1".to_owned(),
        quantity: 1,
    };
    let header = CallHeader {
        timeout: Some(prost_types::Duration::try_from(timeout)?),
        type_name: "acme.orders.v1.CreateOrderRequest".to_owned(),
        ..call_header(Orders::CREATE, request.encode_to_vec())
    };
    raw_call(cluster, node, header).await
}

/// The `Final` frame of `stream`, which must come within [`GRACE`]: a call that waits for the real end of its
/// wait is minutes away from it.
async fn ending<Out>(
    stream: &mut RawStream<Out, InvokeServerFrame>,
) -> Result<Final, Box<dyn Error>> {
    bounded("the call ending", GRACE, final_of(stream)).await?
}

pub(crate) async fn until_in(
    cluster: &Cluster,
    node: usize,
    call_id: CallId,
    wanted: WireState,
) -> Result<(), Box<dyn Error>> {
    until("the call reaching its state", GRACE, || async {
        (recorded(cluster, node, call_id).await.ok()?.state() == wanted).then_some(())
    })
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_that_registers_while_an_at_most_once_call_waits_is_given_the_call_by_its_registration_and_not_by_a_recheck()
-> Test {
    let cluster = cluster_with(waiting_rechecking_every(2, Some(WAIT))).await?;
    let mut call = move_order(&cluster, 0, "moved-1", LONGEST_CALL).await?;
    until_in(&cluster, 0, call.call_id, WireState::Waiting).await?;

    let _responder = cluster.responder(1, "warehouse", 1)?;
    let ended = ending(&mut call.stream).await?;

    assert_eq!(
        triple(ended.outcome.as_ref().ok_or("no outcome")?),
        (WireCode::Ok, WireExecuted::Yes, "")
    );
    Ok(())
}

/// The registration of a second responder on a node dispatches the call that waits for an op only the second
/// serves: the first does not serve that op, and the recheck is out of reach, so nothing but the wake the
/// second registration asks for can have dispatched it. Whether the first registration's own wake has run
/// does not matter: it concerns the ops the first serves.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_registration_on_a_node_dispatches_the_call_waiting_for_an_op_only_it_serves()
-> Test {
    let cluster = cluster_serving_shipping_with(waiting_rechecking_every(1, Some(WAIT))).await?;
    let first = cluster.responder(0, "warehouse", 1)?;
    first.until_ready(GRACE).await?;
    let header = CallHeader {
        timeout: Some(prost_types::Duration::try_from(LONGEST_CALL)?),
        type_name: "acme.shipping.v1.Parcel".to_owned(),
        ..call_header(
            Shipments::DISPATCH,
            shipping::Parcel {
                parcel_id: "p-wake".to_owned(),
            }
            .encode_to_vec(),
        )
    };
    let mut call = raw_call(&cluster, 0, header).await?;
    until_in(&cluster, 0, call.call_id, WireState::Waiting).await?;

    let _second = cluster.shipping_responder(0, "warehouse", 1)?;
    let ended = ending(&mut call.stream).await?;

    assert_eq!(
        triple(ended.outcome.as_ref().ok_or("no outcome")?),
        (WireCode::Ok, WireExecuted::Yes, "")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_at_most_once_call_no_responder_registers_for_ends_no_responders_at_the_end_of_its_wait_and_not_before()
-> Test {
    let cluster = cluster_with(waiting(1)).await?;
    let mut call = move_order(&cluster, 0, "moved-2", LONGEST_CALL).await?;
    until_in(&cluster, 0, call.call_id, WireState::Waiting).await?;

    until_call_watched(&cluster, 0, call.call_id).await?;
    cluster.advance_clock(UNDER_THE_WAIT).await?;
    cluster.until_reapers_passed(ExpiryKind::Wait).await?;
    let before = recorded(&cluster, 0, call.call_id).await?.state();
    cluster.advance_clock(PAST_THE_WAIT).await?;
    let ended = ending(&mut call.stream).await?;

    assert_eq!(before, WireState::Waiting);
    assert_eq!(
        triple(ended.outcome.as_ref().ok_or("no outcome")?),
        (WireCode::NoResponders, WireExecuted::No, "")
    );
    assert_eq!(
        ended.outcome.as_ref().map(|outcome| outcome.attempts),
        Some(0),
        "an at-most-once call that waited was never dispatched, so no attempt is counted"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_wait_of_a_call_survives_the_node_that_admitted_it_and_a_responder_on_another_node_finishes_it()
-> Test {
    let mut cluster = cluster_with(waiting(2)).await?;
    let call = move_order(&cluster, 0, "moved-3", LONGEST_CALL).await?;
    let call_id = call.call_id;
    until_in(&cluster, 0, call_id, WireState::Waiting).await?;
    cluster.nodes[0].kill().await?;
    drop(call);

    let _responder = cluster.responder(1, "warehouse", 1)?;
    until_in(&cluster, 1, call_id, WireState::Completed).await?;

    let status = recorded(&cluster, 1, call_id).await?;
    assert_eq!(
        triple(outcome_of(&status)?),
        (WireCode::Ok, WireExecuted::Yes, "")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_wait_of_a_call_whose_node_died_ends_no_responders_at_the_end_of_its_wait_through_another_nodes_reaper()
-> Test {
    let mut cluster = cluster_with(waiting(2)).await?;
    let call = move_order(&cluster, 0, "moved-4", LONGEST_CALL).await?;
    let call_id = call.call_id;
    until_in(&cluster, 0, call_id, WireState::Waiting).await?;
    cluster.nodes[0].kill().await?;
    drop(call);

    cluster.advance_clock(WAIT + PAST_THE_WAIT).await?;
    until_in(&cluster, 1, call_id, WireState::Completed).await?;

    let status = recorded(&cluster, 1, call_id).await?;
    assert_eq!(
        triple(outcome_of(&status)?),
        (WireCode::NoResponders, WireExecuted::No, "")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_at_least_once_call_waits_queued_and_is_claimed_by_a_responder_that_registers_later()
-> Test {
    let cluster = cluster_with(waiting(2)).await?;
    let order = Behaviour::Answer.order_id("queued");
    let mut call = create(&cluster, 0, &order, LONGEST_CALL).await?;
    until_in(&cluster, 0, call.call_id, WireState::Queued).await?;

    let _responder = cluster.responder(1, "warehouse", 1)?;
    let ended = ending(&mut call.stream).await?;

    assert_eq!(
        triple(ended.outcome.as_ref().ok_or("no outcome")?),
        (WireCode::Ok, WireExecuted::Yes, "")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_at_least_once_call_no_responder_claims_ends_no_responders_at_the_end_of_its_wait()
-> Test {
    let cluster = cluster_with(waiting(1)).await?;
    let order = Behaviour::Answer.order_id("unclaimed");
    let mut call = create(&cluster, 0, &order, LONGEST_CALL).await?;
    until_in(&cluster, 0, call.call_id, WireState::Queued).await?;

    until_call_watched(&cluster, 0, call.call_id).await?;
    cluster.advance_clock(WAIT + PAST_THE_WAIT).await?;
    let ended = ending(&mut call.stream).await?;

    assert_eq!(
        triple(ended.outcome.as_ref().ok_or("no outcome")?),
        (WireCode::NoResponders, WireExecuted::No, "")
    );
    assert_eq!(
        ended.outcome.as_ref().map(|outcome| outcome.attempts),
        Some(1),
        "an at-least-once call that waited was queued as its first attempt, which is counted"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_deadline_outranks_the_wait_of_a_call() -> Test {
    let cluster = cluster_with(waiting(1)).await?;
    let mut call = move_order(&cluster, 0, "moved-5", Duration::from_mins(5)).await?;
    until_in(&cluster, 0, call.call_id, WireState::Waiting).await?;

    until_call_watched(&cluster, 0, call.call_id).await?;
    cluster.advance_clock(Duration::from_mins(6)).await?;
    let ended = ending(&mut call.stream).await?;

    assert_eq!(
        triple(ended.outcome.as_ref().ok_or("no outcome")?),
        (WireCode::DeadlineExceeded, WireExecuted::No, "")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_of_an_at_most_once_call_that_waits_ends_it_cancelled_nothing_executed_and_the_end_of_its_wait_changes_nothing()
-> Test {
    let cluster = cluster_with(waiting(1)).await?;
    let mut call = move_order(&cluster, 0, "moved-6", LONGEST_CALL).await?;
    until_in(&cluster, 0, call.call_id, WireState::Waiting).await?;

    call.stream.send(cancel_frame("changed my mind")).await?;
    let ended = ending(&mut call.stream).await?;
    cluster.advance_clock(WAIT + PAST_THE_WAIT).await?;
    cluster.until_reapers_passed(ExpiryKind::Wait).await?;

    let outcome = ended.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(triple(outcome), (WireCode::Cancelled, WireExecuted::No, ""));
    assert_eq!(outcome.attempts, 0, "the call never left the wait");
    let status = recorded(&cluster, 0, call.call_id).await?;
    assert_eq!(status.state(), WireState::Completed);
    let kept = outcome_of(&status)?;
    assert_eq!(triple(kept), (WireCode::Cancelled, WireExecuted::No, ""));
    assert_eq!(kept.attempts, 0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_of_an_at_least_once_call_that_waits_queued_ends_it_cancelled_nothing_executed_and_the_end_of_its_wait_changes_nothing()
-> Test {
    let cluster = cluster_with(waiting(1)).await?;
    let order = Behaviour::Answer.order_id("queued-cancelled");
    let mut call = create(&cluster, 0, &order, LONGEST_CALL).await?;
    until_in(&cluster, 0, call.call_id, WireState::Queued).await?;

    call.stream.send(cancel_frame("changed my mind")).await?;
    let ended = ending(&mut call.stream).await?;
    cluster.advance_clock(WAIT + PAST_THE_WAIT).await?;
    cluster.until_reapers_passed(ExpiryKind::Queue).await?;

    let outcome = ended.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(triple(outcome), (WireCode::Cancelled, WireExecuted::No, ""));
    let status = recorded(&cluster, 0, call.call_id).await?;
    assert_eq!(status.state(), WireState::Completed);
    let kept = outcome_of(&status)?;
    assert_eq!(triple(kept), (WireCode::Cancelled, WireExecuted::No, ""));
    assert_eq!(
        (outcome.attempts, kept.attempts),
        (1, 1),
        "the queued call was counted as its first attempt"
    );
    Ok(())
}

/// An `Orders/Reserve` of `reservation_id`, delivered at most once and idempotent on the reservation id.
fn reserve_header(reservation_id: &str, timeout: Duration) -> Result<CallHeader, Box<dyn Error>> {
    let request = pb::ReserveRequest {
        reservation_id: Some(reservation_id.to_owned()),
        sku: "A-1".to_owned(),
    };
    Ok(CallHeader {
        timeout: Some(prost_types::Duration::try_from(timeout)?),
        type_name: "acme.orders.v1.ReserveRequest".to_owned(),
        ..call_header(Orders::RESERVE, request.encode_to_vec())
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_of_an_at_most_once_call_that_waits_attaches_and_one_registration_serves_both()
-> Test {
    let cluster = cluster_with(waiting_rechecking_every(2, Some(WAIT))).await?;
    let first = raw_call(&cluster, 0, reserve_header("r-1", LONGEST_CALL)?).await?;
    until_in(&cluster, 0, first.call_id, WireState::Waiting).await?;
    let calls_before = written(&cluster).await?.call_keys;
    let client = cluster.raw_client(1).await?;
    let mut second = client.invoke();

    second
        .send(InvokeClientFrame {
            frame: Some(invoke_client_frame::Frame::Header(reserve_header(
                "r-1",
                LONGEST_CALL,
            )?)),
        })
        .await?;
    let duplicate = accepted_frame(&mut second).await?;
    let calls_after = written(&cluster).await?.call_keys;
    let still_waiting = recorded(&cluster, 0, first.call_id).await?.state();
    let _responder = cluster.responder(1, "warehouse", 1)?;
    let mut first = first;
    let first_final = ending(&mut first.stream).await?;
    let second_final = ending(&mut second).await?;

    assert!(duplicate.attached);
    assert_eq!(duplicate.call_id, first.call_id.to_string());
    assert_eq!(calls_after, calls_before, "the duplicate wrote no call");
    assert_eq!(still_waiting, WireState::Waiting);
    for done in [&first_final, &second_final] {
        let outcome = done.outcome.as_ref().ok_or("no outcome")?;
        assert_eq!(
            (triple(outcome), outcome.attempts, outcome.call_id.as_str()),
            (
                (WireCode::Ok, WireExecuted::Yes, ""),
                1,
                duplicate.call_id.as_str()
            )
        );
    }
    Ok(())
}
