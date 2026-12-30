//! What scenarios share: starting a cluster, scripting calls, reading outcomes.

use std::error::Error;
use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_contract_fixtures::billing_contract::{self, Invoices};
use ostrel_contract_fixtures::example_contract::{self, Orders};
use ostrel_contract_fixtures::shipping_contract::{Shipments, pb as shipping};
use ostrel_core::armed_waits::{RETRY_TIMER_KIND, reaper_label};
use ostrel_core::dispatch::retry_timers::RETRY_TIMER_GRACE;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::{ConfigOptions, RetrySpec};
use ostrel_e2e::metrics;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::raw_client::{RawStream, call_header};
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::{CALL_TIMEOUT_NO_DELAY_REACHES, GRACE, bounded, read_within};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::Jitter;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Accepted, AttachClientFrame, AttachHeader, BranchResult, CallStatus, CancelCall,
    Executed as WireExecuted, Final, GetCallRequest, InvokeClientFrame, InvokeServerFrame, Outcome,
    OutcomeCode as WireCode, attach_client_frame, invoke_client_frame, invoke_server_frame,
};
use ostrel_sdk::{Attachment, Call, CallHandle, CallTimeout, Client, Completion, Failure};
use prost::Message as _;

pub(crate) type Test = Result<(), Box<dyn Error>>;

const NODE_BINARY: &str = env!("CARGO_BIN_EXE_ostrel-e2e-node");
const RESPONDER_BINARY: &str = env!("CARGO_BIN_EXE_ostrel-e2e-responder");

/// The package of the billing contract, which the testkit does not name.
pub(crate) const BILLING_PACKAGE: &str = "acme.billing.v1";

pub(crate) fn node_binary() -> std::path::PathBuf {
    NODE_BINARY.into()
}

pub(crate) fn responder_binary() -> std::path::PathBuf {
    RESPONDER_BINARY.into()
}

pub(crate) fn options(nodes: usize) -> ClusterOptions {
    ClusterOptions::new(NODE_BINARY, RESPONDER_BINARY, nodes)
}

/// A cluster of `nodes` nodes with the orders and billing contracts pushed and served on every node.
pub(crate) async fn cluster_serving_contracts(nodes: usize) -> Result<Cluster, Box<dyn Error>> {
    cluster_with(options(nodes)).await
}

/// As [`cluster_serving_contracts`], with nodes that claim for a registration only when asked, so that a
/// scenario can wait for every registration's seat to hold its credits before it admits a call.
pub(crate) async fn cluster_claiming_only_when_asked(
    nodes: usize,
) -> Result<Cluster, Box<dyn Error>> {
    cluster_with(options(nodes).claiming_only_when_asked()).await
}

pub(crate) async fn cluster_with(options: ClusterOptions) -> Result<Cluster, Box<dyn Error>> {
    with_contracts(Cluster::start(options).await?).await
}

/// `cluster` with the orders and billing contracts pushed and served on every node.
pub(crate) async fn with_contracts(cluster: Cluster) -> Result<Cluster, Box<dyn Error>> {
    for (package, descriptor_set) in [
        (example_contract::PACKAGE, example_contract::DESCRIPTOR_SET),
        (BILLING_PACKAGE, billing_contract::DESCRIPTOR_SET),
    ] {
        let pushed = cluster.push_everywhere(0, package, descriptor_set).await?;
        assert_eq!(pushed.status, 200, "{package}: {:?}", pushed.body);
    }
    Ok(cluster)
}

/// A cluster of three nodes serving the example contracts, and the index of a fourth whose data listener
/// exposes only a label no op carries, so that it hides every op the other three serve.
pub(crate) async fn cluster_with_a_listener_that_hides_every_op()
-> Result<(Cluster, usize), Box<dyn Error>> {
    let mut cluster = cluster_serving_contracts(3).await?;
    let hiding = cluster.spawn_node_exposing(&["elsewhere"]).await?;
    Ok((cluster, hiding))
}

/// A cluster of `nodes` nodes with the shipping contract pushed too, on every node.
pub(crate) async fn cluster_serving_shipping(nodes: usize) -> Result<Cluster, Box<dyn Error>> {
    cluster_serving_shipping_with(options(nodes)).await
}

/// A cluster started as `options` say, with the shipping contract pushed too, on every node.
pub(crate) async fn cluster_serving_shipping_with(
    options: ClusterOptions,
) -> Result<Cluster, Box<dyn Error>> {
    let cluster = cluster_with(options).await?;
    let pushed = cluster
        .push_everywhere(
            0,
            ostrel_contract_fixtures::shipping_contract::PACKAGE,
            ostrel_contract_fixtures::shipping_contract::DESCRIPTOR_SET,
        )
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    Ok(cluster)
}

/// A cluster started as `options` say, with the broadcast contract pushed too, on every node.
pub(crate) async fn cluster_serving_broadcast_with(
    options: ClusterOptions,
) -> Result<Cluster, Box<dyn Error>> {
    let cluster = cluster_with(options).await?;
    let pushed = cluster
        .push_everywhere(
            0,
            ostrel_contract_fixtures::broadcast_contract::PACKAGE,
            ostrel_contract_fixtures::broadcast_contract::DESCRIPTOR_SET,
        )
        .await?;
    assert_eq!(pushed.status, 200, "{:?}", pushed.body);
    Ok(cluster)
}

/// An `Orders/Move` call that behaves as `behaviour` says.
pub(crate) fn move_call(
    behaviour: &Behaviour,
    tag: &str,
    timeout: Duration,
) -> Result<Call, Box<dyn Error>> {
    let request = example_contract::pb::CancelOrderRequest {
        order_id: behaviour.order_id(tag),
    };
    Ok(Call::of(Orders::MOVE.parse()?, request.encode_to_vec())
        .request_type("acme.orders.v1.CancelOrderRequest".to_owned())
        .timeout(CallTimeout::try_from(timeout)?))
}

/// An `Invoices/Issue` call for `order_id`, which behaves as the order id scripts.
pub(crate) fn issue_call(order_id: &str, timeout: Duration) -> Result<Call, Box<dyn Error>> {
    let request = billing_contract::pb::IssueRequest {
        order_id: order_id.to_owned(),
    };
    Ok(Call::of(Invoices::ISSUE.parse()?, request.encode_to_vec())
        .request_type("acme.billing.v1.IssueRequest".to_owned())
        .timeout(CallTimeout::try_from(timeout)?))
}

/// A `Shipments/Dispatch` call for `parcel_id`, which behaves as the parcel id scripts.
pub(crate) fn dispatch_call(parcel_id: &str, timeout: Duration) -> Result<Call, Box<dyn Error>> {
    parcel_call(Shipments::DISPATCH, parcel_id, timeout)
}

/// A `Shipments/Route` call for `parcel_id`, which names no group yet.
pub(crate) fn route_call(parcel_id: &str, timeout: Duration) -> Result<Call, Box<dyn Error>> {
    parcel_call(Shipments::ROUTE, parcel_id, timeout)
}

/// A `Shipments/Sort` call for `parcel_id`, which behaves as the parcel id scripts.
pub(crate) fn sort_call(parcel_id: &str, timeout: Duration) -> Result<Call, Box<dyn Error>> {
    parcel_call(Shipments::SORT, parcel_id, timeout)
}

fn parcel_call(op: &str, parcel_id: &str, timeout: Duration) -> Result<Call, Box<dyn Error>> {
    let request = shipping::Parcel {
        parcel_id: parcel_id.to_owned(),
    };
    Ok(Call::of(op.parse()?, request.encode_to_vec())
        .request_type("acme.shipping.v1.Parcel".to_owned())
        .timeout(CallTimeout::try_from(timeout)?))
}

/// What `GetCall` answers for `call_id`, read through `node` with the result.
pub(crate) async fn recorded(
    cluster: &Cluster,
    node: usize,
    call_id: CallId,
) -> Result<CallStatus, Box<dyn Error>> {
    Ok(cluster
        .raw_client(node)
        .await?
        .get_call(GetCallRequest {
            call_id: call_id.to_string(),
            include_result: true,
            on_behalf_of: String::new(),
        })
        .await?)
}

/// What a cluster holds of the calls it admitted: what its nodes counted and what Redis keeps.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Written {
    /// Calls the nodes admitted, summed over the cluster.
    pub admitted: f64,
    /// Calls the nodes ended, summed over the cluster.
    pub ended: f64,
    /// The keys of Redis that hold a call.
    pub call_keys: Vec<String>,
}

/// The outcomes under which a node counts a call its admission refused: such a call was neither admitted nor
/// ran, though its admission was timed and it is counted among the calls. `INTERNAL` is one: a Backend that finds
/// the admission invalid, and a duplicate whose original cannot be confirmed, are counted under it, so a scenario
/// that reads `written` ends no call `INTERNAL`. An admission the Backend did not confirm is timed and counted
/// nowhere: `written` takes it for an admitted call, which it is only if the call exists.
const REFUSAL_OUTCOMES: [&str; 6] = [
    "REJECTED",
    "THROTTLED",
    "UNAVAILABLE",
    "IDEMPOTENCY_CONFLICT",
    "RESULT_EXPIRED",
    "INTERNAL",
];

pub(crate) async fn written(cluster: &Cluster) -> Result<Written, Box<dyn Error>> {
    let mut admitted = 0.0;
    let mut ended = 0.0;
    for node in &cluster.nodes {
        let samples = metrics::parse(&node.metrics().await?);
        let refused: f64 = REFUSAL_OUTCOMES
            .iter()
            .map(|outcome| metrics::sum(&samples, "ostrel_calls_total", &[("outcome", outcome)]))
            .sum();
        admitted +=
            metrics::sum(&samples, "ostrel_admission_duration_seconds_count", &[]) - refused;
        ended += metrics::sum(&samples, "ostrel_calls_total", &[]) - refused;
    }
    Ok(Written {
        admitted,
        ended,
        call_keys: cluster.redis.call_record_keys().await?,
    })
}

/// The outcome of `status`, or the error saying that the call has none.
pub(crate) fn outcome_of(status: &CallStatus) -> Result<&Outcome, Box<dyn Error>> {
    status
        .outcome
        .as_ref()
        .ok_or_else(|| format!("the call has no outcome: {status:?}").into())
}

/// The code, what was executed and the detail code of `outcome`, as the wire names them.
pub(crate) fn triple(outcome: &Outcome) -> (WireCode, WireExecuted, &str) {
    (outcome.code(), outcome.executed(), &outcome.detail_code)
}

/// Submits `call` and answers the handle of the call once Ostrel accepted it.
pub(crate) async fn accepted(client: &Client, call: Call) -> Result<CallHandle, Box<dyn Error>> {
    match client.start(call).await {
        Ok(Attachment::Running(handle)) => Ok(handle),
        Ok(Attachment::Ended(completion)) => {
            Err(format!("the call ended before it was accepted: {completion:?}").into())
        }
        Err(failure) => Err(format!("the call was not accepted: {failure:?}").into()),
    }
}

/// Answers once the watch of `call_id` held for the one caller that waits on it is open on `node`. A watch the
/// Backend has not subscribed by the time the node's manual clock passes its bound polls instead, and a poll on a
/// clock nobody moves again never comes: a scenario that moves the clock and then reads the end of a call waits
/// for the watch of that call first.
pub(crate) async fn until_call_watched(
    cluster: &Cluster,
    node: usize,
    call_id: CallId,
) -> Result<(), Box<dyn Error>> {
    until_call_watched_by(cluster, node, call_id, 1).await
}

/// The id of the one call the Backend holds a record of, for a scenario whose SDK caller never shows it.
pub(crate) async fn the_only_call(cluster: &Cluster) -> Result<CallId, Box<dyn Error>> {
    let mut ids: Vec<CallId> = cluster
        .redis
        .call_record_keys()
        .await?
        .iter()
        .filter_map(|key| key.rsplit_once("call:"))
        .filter_map(|(_, id)| id.parse().ok())
        .collect();
    ids.dedup();
    match ids.as_slice() {
        [only] => Ok(*only),
        other => Err(format!("the Backend holds {} calls, not one", other.len()).into()),
    }
}

/// [`until_call_watched`] for a call that `parties` wait on at `node`, each with a watch of its own.
pub(crate) async fn until_call_watched_by(
    cluster: &Cluster,
    node: usize,
    call_id: CallId,
    parties: usize,
) -> Result<(), Box<dyn Error>> {
    cluster
        .until_exactly_instances_live(
            node,
            &ostrel_core::armed_waits::instance_label(
                ostrel_core::armed_waits::CALL_WATCH_LABEL,
                &call_id,
            ),
            parties,
        )
        .await?;
    Ok(())
}

/// The dispatches `node` has asked its Backend for so far, which a scenario reads before it starts the responder
/// whose registration wakes the calls waiting for it, to read after the wake that the wake asked for none.
pub(crate) async fn dispatches_of(cluster: &Cluster, node: usize) -> Result<f64, Box<dyn Error>> {
    let dispatches = per_node(
        cluster,
        "ostrel_backend_requests_seconds_count",
        &[("method", "dispatch")],
    )
    .await?;
    dispatches
        .get(node)
        .map(|count| count + 0.0)
        .ok_or_else(|| format!("the cluster has no node {node}").into())
}

/// That the wake of the calls waiting for the ops of a responder registered on `node` was served and left the
/// calls it found alone: the registration counted its wake request before it was answered, so the wake of `node`
/// is waited for (a request still in flight cannot satisfy that wait), and the dispatches `node` asked of its
/// Backend since `dispatches_before` are then none. A wake that listed a call in `BACKOFF` would ask the Backend
/// to dispatch it, which the Backend refuses as stale and a scenario that reads only the call cannot tell from a
/// wake that did nothing; the count of the requests is what a correct wake leaves unchanged, provided the
/// scenario's clock stands still, so that no timer or reaper dispatches in between.
pub(crate) async fn until_the_wake_left_the_calls_alone(
    cluster: &Cluster,
    node: usize,
    dispatches_before: f64,
) -> Result<(), Box<dyn Error>> {
    cluster.until_wakes_served(node).await?;
    let dispatches_after = dispatches_of(cluster, node).await?;
    if (dispatches_after - dispatches_before).abs() > f64::EPSILON {
        return Err(format!(
            "the wake of node {node} asked its Backend to dispatch calls although none waited for a responder: its Backend dispatches went from {dispatches_before} to {dispatches_after}"
        )
        .into());
    }
    Ok(())
}

/// That the wake of the calls waiting for the ops of a responder registered on `node` was served and left them
/// alone ([`until_the_wake_left_the_calls_alone`]), and that the responder `call` can only reach has then claimed,
/// executed and answered it, ending it `OK`. `call` must be one no other live responder serves, and its order
/// must not be one the scenario counts.
pub(crate) async fn until_the_responder_served(
    cluster: &Cluster,
    node: usize,
    dispatches_before: f64,
    client: &Client,
    call: Call,
) -> Result<(), Box<dyn Error>> {
    until_the_wake_left_the_calls_alone(cluster, node, dispatches_before).await?;
    let handle = accepted(client, call).await?;
    let completion = bounded("the serving call ending", GRACE, handle.result()).await?;
    match completion {
        Completion::Response(_) => Ok(()),
        other @ (Completion::Declared(_) | Completion::Failed(_)) => {
            Err(format!("the serving call was expected to answer, and ended {other:?}").into())
        }
    }
}

/// The number of the invoice a call ended with, or the error saying how it ended instead.
pub(crate) fn invoice_of(completion: Completion) -> Result<String, Box<dyn Error>> {
    match completion {
        Completion::Response(payload) => {
            Ok(billing_contract::pb::Invoice::decode(payload.as_slice())?.number)
        }
        other @ (Completion::Declared(_) | Completion::Failed(_)) => {
            Err(format!("the call was expected to answer, and ended {other:?}").into())
        }
    }
}

/// The failure a call ended with, or an error saying what it ended with instead.
pub(crate) fn failed(completion: Completion) -> Result<Failure, Box<dyn Error>> {
    match completion {
        Completion::Failed(failure) => Ok(failure),
        other @ (Completion::Response(_) | Completion::Declared(_)) => {
            Err(format!("the call was expected to fail, and ended {other:?}").into())
        }
    }
}

/// A heartbeat that does not come within a scenario: the free credits a responder advertises are the ones it
/// had when it registered, so a call dispatched while its only credit is spent is queued, not refused.
const HEARTBEAT: Duration = Duration::from_mins(2);
const LEASE: Duration = Duration::from_mins(6);
/// How long a claimed call may wait for a responder with a free credit before a node ends it.
const QUEUE_HOLD: Duration = CALL_TIMEOUT_NO_DELAY_REACHES;
/// The deadline of the calls a scenario makes where the deadline plays no part.
pub(crate) const LONG_CALL: Duration = CALL_TIMEOUT_NO_DELAY_REACHES;

/// A cluster whose only responder registers the Orders and Invoices contracts, each with one credit of its own,
/// and spends both on calls that never end, so that every call of either contract after them waits in the queue,
/// unclaimed.
pub(crate) struct Busy {
    pub cluster: Cluster,
    pub responder: ResponderProcess,
    pub caller: Client,
    /// The `Invoices/Issue` call that holds the Invoices registration's credit.
    pub occupying: CallHandle,
    /// The `Orders/Create` call that holds the Orders registration's credit.
    pub occupying_orders: CallHandle,
}

pub(crate) async fn busy_responder_cluster() -> Result<Busy, Box<dyn Error>> {
    busy_responder_cluster_on(options(3)).await
}

/// As [`busy_responder_cluster`], on the nodes `base` describes, whose timing it replaces.
pub(crate) async fn busy_responder_cluster_on(
    base: ClusterOptions,
) -> Result<Busy, Box<dyn Error>> {
    let cluster = cluster_with(ClusterOptions {
        timing: Timing {
            claim_grace: QUEUE_HOLD,
            heartbeat_interval: HEARTBEAT,
            lease_ttl: LEASE,
            ..Timing::default()
        },
        ..base
    })
    .await?;
    let responder = cluster.responder(1, "warehouse", 1)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::Hang.order_id("occupying");
    let occupying = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    responder
        .event(
            "the Invoices credit taken",
            &format!("started {order}"),
            GRACE,
        )
        .await?;
    let orders = Behaviour::Hang.order_id("occupying-orders");
    let occupying_orders = accepted(&caller, create_call(&orders, LONG_CALL)?).await?;
    responder
        .event(
            "the Orders credit taken",
            &format!("started {orders}"),
            GRACE,
        )
        .await?;
    Ok(Busy {
        cluster,
        responder,
        caller,
        occupying,
        occupying_orders,
    })
}

/// The first frame of an `Invoke` for an `Invoices/Issue` of `order_id`.
pub(crate) fn issue_header_frame(order_id: &str) -> InvokeClientFrame {
    InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(call_header(
            Invoices::ISSUE,
            billing_contract::pb::IssueRequest {
                order_id: order_id.to_owned(),
            }
            .encode_to_vec(),
        ))),
    }
}

/// The header frame of an `Orders/Create` call for `order_id` that may run for as long as any call can.
pub(crate) fn create_header_frame(order_id: &str) -> InvokeClientFrame {
    let request = example_contract::pb::CreateOrderRequest {
        order_id: order_id.to_owned(),
        sku: "A-1".to_owned(),
        quantity: 1,
    };
    let mut header = call_header(Orders::CREATE, request.encode_to_vec());
    header.timeout = prost_types::Duration::try_from(LONGEST_CALL).ok();
    InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(header)),
    }
}

/// A `Cancel` frame of the caller's own stream.
pub(crate) fn cancel_frame(reason: &str) -> InvokeClientFrame {
    InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Cancel(CancelCall {
            reason: reason.to_owned(),
        })),
    }
}

/// The call id of the `Accepted` frame the node writes next, skipping the keepalives before it.
pub(crate) async fn accepted_call_id<Out>(
    stream: &mut RawStream<Out, InvokeServerFrame>,
) -> Result<CallId, Box<dyn Error>> {
    read_within::<_, Box<dyn Error>>("the Accepted frame of a call", GRACE, async {
        loop {
            match stream.next(GRACE).await?.and_then(|frame| frame.frame) {
                Some(invoke_server_frame::Frame::Accepted(accepted)) => {
                    return Ok(accepted.call_id.parse()?);
                }
                Some(invoke_server_frame::Frame::Keepalive(_)) => {}
                other => {
                    return Err(format!("the stream answered {other:?} before Accepted").into());
                }
            }
        }
    })
    .await
}

/// The `Accepted` frame the node writes next, skipping the keepalives before it.
pub(crate) async fn accepted_frame<Out>(
    stream: &mut RawStream<Out, InvokeServerFrame>,
) -> Result<Accepted, Box<dyn Error>> {
    read_within::<_, Box<dyn Error>>("the Accepted frame of a call", GRACE, async {
        loop {
            match stream.next(GRACE).await?.and_then(|frame| frame.frame) {
                Some(invoke_server_frame::Frame::Accepted(accepted)) => return Ok(accepted),
                Some(invoke_server_frame::Frame::Keepalive(_)) => {}
                other => {
                    return Err(format!("the stream answered {other:?} before Accepted").into());
                }
            }
        }
    })
    .await
}

/// The `Final` frame the node writes next, skipping the frames of a call that is not a Broadcast before it.
/// A `branch` frame is a failure: only a Broadcast is sent them.
pub(crate) async fn final_of<Out>(
    stream: &mut RawStream<Out, InvokeServerFrame>,
) -> Result<Final, Box<dyn Error>> {
    read_within::<_, Box<dyn Error>>("the Final frame of a call", GRACE, async {
        loop {
            match stream.next(GRACE).await?.and_then(|frame| frame.frame) {
                Some(invoke_server_frame::Frame::Final(done)) => return Ok(done),
                Some(
                    invoke_server_frame::Frame::Keepalive(_)
                    | invoke_server_frame::Frame::Accepted(_),
                ) => {}
                other => return Err(format!("the stream answered {other:?} before Final").into()),
            }
        }
    })
    .await
}

/// What a Broadcast that is never decided is waited for, in all: the keepalives of the stream do not extend it.
pub(crate) const BROADCAST_FINAL_BOUND: Duration = Duration::from_secs(30);

/// The `Final` frame of a Broadcast, after the `branch` frames of a caller that lists `broadcast`, which must
/// be exactly one per branch the `Final` carries, each equal to the entry of its group, all before the
/// `Final`, and nothing after it. The whole wait is bounded, so that a Broadcast nothing decides fails with
/// the stall that names it.
pub(crate) async fn broadcast_final_of<Out>(
    stream: &mut RawStream<Out, InvokeServerFrame>,
) -> Result<Final, Box<dyn Error>> {
    broadcast_final_within(stream, BROADCAST_FINAL_BOUND).await
}

/// [`broadcast_final_of`] with `bound` as the whole wait for the `Final` frame.
pub(crate) async fn broadcast_final_within<Out>(
    stream: &mut RawStream<Out, InvokeServerFrame>,
    bound: Duration,
) -> Result<Final, Box<dyn Error>> {
    broadcast_final_after(stream, Vec::new(), bound).await
}

/// [`broadcast_final_within`] for a stream whose `branch` frames `frames` were read already.
pub(crate) async fn broadcast_final_after<Out>(
    stream: &mut RawStream<Out, InvokeServerFrame>,
    mut frames: Vec<BranchResult>,
    bound: Duration,
) -> Result<Final, Box<dyn Error>> {
    let done = bounded(
        "the Final frame of a Broadcast",
        bound,
        final_after_branches(stream, &mut frames),
    )
    .await??;
    if stream.next(GRACE).await?.is_some() {
        return Err("a frame followed the Final frame".into());
    }
    assert_frames_are_the_branches_of(&frames, &done)?;
    Ok(done)
}

/// The `branch` frames of a Broadcast that is not decided yet, read until one has come of each of `groups`: the
/// branches of those groups have ended. A `Final` frame before that is a failure, and the whole wait is bounded.
pub(crate) async fn branch_frames_of<Out>(
    stream: &mut RawStream<Out, InvokeServerFrame>,
    groups: &[&str],
) -> Result<Vec<BranchResult>, Box<dyn Error>> {
    bounded(
        "the branch frames of the groups",
        BROADCAST_FINAL_BOUND,
        branches_of_groups(stream, groups),
    )
    .await?
}

async fn branches_of_groups<Out>(
    stream: &mut RawStream<Out, InvokeServerFrame>,
    groups: &[&str],
) -> Result<Vec<BranchResult>, Box<dyn Error>> {
    let mut frames: Vec<BranchResult> = Vec::new();
    while !groups
        .iter()
        .all(|group| frames.iter().any(|frame| frame.group == *group))
    {
        match stream.next(GRACE).await?.and_then(|frame| frame.frame) {
            Some(invoke_server_frame::Frame::Branch(branch)) => frames.push(branch),
            Some(
                invoke_server_frame::Frame::Keepalive(_) | invoke_server_frame::Frame::Accepted(_),
            ) => {}
            other => {
                return Err(format!(
                    "the stream answered {other:?} before the branches of {groups:?} ended"
                )
                .into());
            }
        }
    }
    Ok(frames)
}

/// Reads until the `Final` frame, each frame with no bound of its own: the caller bounds the whole wait, so
/// that only one timer decides when it gives up.
async fn final_after_branches<Out>(
    stream: &mut RawStream<Out, InvokeServerFrame>,
    frames: &mut Vec<BranchResult>,
) -> Result<Final, Box<dyn Error>> {
    loop {
        match stream
            .next_within_the_bound_of_the_caller()
            .await?
            .and_then(|frame| frame.frame)
        {
            Some(invoke_server_frame::Frame::Final(done)) => return Ok(done),
            Some(invoke_server_frame::Frame::Branch(branch)) => frames.push(branch),
            Some(
                invoke_server_frame::Frame::Keepalive(_) | invoke_server_frame::Frame::Accepted(_),
            ) => {}
            other => return Err(format!("the stream answered {other:?} before Final").into()),
        }
    }
}

/// That `frames` are one per branch of `done`, each equal to its entry.
pub(crate) fn assert_frames_are_the_branches_of(
    frames: &[BranchResult],
    done: &Final,
) -> Result<(), Box<dyn Error>> {
    let mut sent: Vec<&BranchResult> = frames.iter().collect();
    sent.sort_by(|left, right| left.group.cmp(&right.group));
    let mut carried: Vec<&BranchResult> = done.branches.iter().collect();
    carried.sort_by(|left, right| left.group.cmp(&right.group));
    if sent != carried {
        return Err(format!(
            "the branch frames are not one per branch of the Final frame, each equal to its entry: \
             frames {frames:?}, Final {:?}",
            done.branches
        )
        .into());
    }
    Ok(())
}

/// The first frame of an `Attach` to `call_id`, which asks for the call's own timeout.
pub(crate) fn attach_header_frame(call_id: CallId) -> AttachClientFrame {
    AttachClientFrame {
        frame: Some(attach_client_frame::Frame::Header(AttachHeader {
            call_id: call_id.to_string(),
            ..AttachHeader::default()
        })),
    }
}

/// The value of the series of `name` that carry `labels`, summed over every node of the cluster.
pub(crate) async fn summed(
    cluster: &Cluster,
    name: &str,
    labels: &[(&str, &str)],
) -> Result<f64, Box<dyn Error>> {
    Ok(per_node(cluster, name, labels).await?.into_iter().sum())
}

/// The value of the series of `name` that carry `labels`, on each node of the cluster in turn.
pub(crate) async fn per_node(
    cluster: &Cluster,
    name: &str,
    labels: &[(&str, &str)],
) -> Result<Vec<f64>, Box<dyn Error>> {
    let mut values = Vec::new();
    for node in &cluster.nodes {
        values.push(metrics::sum(
            &metrics::parse(&node.metrics().await?),
            name,
            labels,
        ));
    }
    Ok(values)
}

/// Waits until the record of the call shows it backing off: the end of its attempt is recorded and its retry is
/// scheduled from the clock as it stood then, so a scenario that moves the clock afterwards moves it past nothing
/// that was not already decided.
pub(crate) async fn until_backing_off(
    cluster: &Cluster,
    call_id: CallId,
) -> Result<(), Box<dyn Error>> {
    ostrel_e2e::wait::until("the call backing off", GRACE, || async {
        let status = recorded(cluster, 0, call_id).await.ok()?;
        (status.state() == ostrel_gateway_proto::ostrel::gateway::v1::CallState::Backoff)
            .then_some(())
    })
    .await?;
    Ok(())
}

pub(crate) use ostrel_e2e::config_options::TOKENS_OUT_OF_REACH_OF_THE_CLOCK;

/// How far the clock goes to end the second a retried invocation keeps the Session that failed away: more than
/// the second, which only a move of the clock passes.
pub(crate) const PAST_THE_AVOIDING: Duration = Duration::from_secs(2);

/// Waits until the retry of the call is queued, which it is only once its backoff has passed and the Session
/// that failed is the only one to serve it, and then moves the clock past the second the Backend keeps that
/// Session from it.
pub(crate) async fn past_the_avoiding_of_the_retry(
    cluster: &Cluster,
    call_id: CallId,
) -> Result<(), Box<dyn Error>> {
    ostrel_e2e::wait::until("the retry queued", GRACE, || async {
        let status = recorded(cluster, 0, call_id).await.ok()?;
        (status.state() == ostrel_gateway_proto::ostrel::gateway::v1::CallState::Queued)
            .then_some(())
    })
    .await?;
    cluster.advance_clock(PAST_THE_AVOIDING).await?;
    Ok(())
}

/// Waits until the nodes together have recorded the end of `at_least` attempts with `outcome`, which a node
/// counts once the Backend holds the end: for a call with several branches, where the state of the call says
/// nothing of one branch.
pub(crate) async fn until_attempts_ended(
    cluster: &Cluster,
    outcome: &str,
    at_least: f64,
) -> Result<(), Box<dyn Error>> {
    ostrel_e2e::wait::until("an attempt's end recorded", GRACE, || async {
        let ended = summed(cluster, "ostrel_attempts_total", &[("outcome", outcome)])
            .await
            .ok()?;
        (ended >= at_least).then_some(())
    })
    .await?;
    Ok(())
}

/// The first backoff of the retries of a [`retrying`] cluster: with equal jitter, the first retry waits at
/// least half of it and at most all of it. The manual clock stands still between the jumps of a scenario, so a
/// backoff ends only by a jump that passes it.
pub(crate) const FIRST_BACKOFF: Duration = Duration::from_mins(10);
/// How far the clock goes to reach the retry timer of a first retry whatever its draw: the longest first backoff
/// and the grace the timer waits after the instant of its retry.
pub(crate) const PAST_THE_FIRST_BACKOFF: Duration = FIRST_BACKOFF.saturating_add(RETRY_TIMER_GRACE);

/// Waits until the reaper of retries that are due sleeps on every node, so that the move of the clock that follows
/// reaches it: a retry that an attempt's timeout scheduled has no timer, and the reaper applies it only for a move
/// that finds it asleep. The reaper has no grace, so [`FIRST_BACKOFF`], the longest first backoff, reaches it.
pub(crate) async fn until_the_retry_reapers_sleep(cluster: &Cluster) -> Result<(), Box<dyn Error>> {
    cluster
        .until_every_node_asleep(&reaper_label(ExpiryKind::RetryDue).to_string())
        .await?;
    Ok(())
}

/// Waits until the retry timers of the cluster are armed and asleep, so that the move of the clock that follows
/// reaches the timer of every retry that is backing off: a timer that is awake reads the clock after the move and
/// sleeps past it, and a timer not yet armed is not there to wait for. Call it once the call is backing off.
pub(crate) async fn until_the_retry_timers_sleep(cluster: &Cluster) -> Result<(), Box<dyn Error>> {
    cluster
        .until_instances_asleep_on_some_node(RETRY_TIMER_KIND)
        .await?;
    Ok(())
}
/// Moves the clock by `by`, with the heartbeats of the nodes it leaves alive renewing their leases, and answers
/// once the reaper of `kind` of every node in `nodes` was woken by the move, passed and read the clock again: a
/// scenario that then reads that nothing ended read it after the reaper had its chance to end it.
pub(crate) async fn advance_clock_through_a_reaper_pass(
    cluster: &Cluster,
    kind: ExpiryKind,
    nodes: &[usize],
    by: Duration,
) -> Test {
    let label = reaper_label(kind).to_string();
    let mut asleep = Vec::with_capacity(nodes.len());
    for node in nodes {
        asleep.push(cluster.until_asleep(*node, &label).await?);
    }
    cluster.advance_clock_past_a_node_lease(by).await?;
    for (node, after) in nodes.iter().zip(asleep) {
        cluster.until_asleep_after(*node, &label, after).await?;
    }
    Ok(())
}

/// How long an attempt lease of a [`retrying`] cluster lasts on its manual clock.
pub(crate) const LEASE_TTL: Duration = Duration::from_mins(15);
/// `options` with tokens that no jump of the manual clock reaches, for a scenario that moves the clock by a lease.
pub(crate) fn with_tokens_out_of_reach_of_the_clock(mut options: ClusterOptions) -> ClusterOptions {
    options.extra.options.token_ttl = Some(TOKENS_OUT_OF_REACH_OF_THE_CLOCK);
    options
}

/// A heartbeat that flows in real time: a scenario that moves the clock by more than a lease and waits for the
/// registrations to be renewed (`advance_clock_renewing`) needs the responders' heartbeats to land inside the
/// failure bound. Far below a third of [`LEASE_TTL`], which no stall of a machine crosses.
pub(crate) const HEARTBEAT_THAT_RENEWS: Duration = Duration::from_secs(1);
/// The longest call of a [`retrying`] cluster.
pub(crate) const LONGEST_CALL: Duration = Duration::from_hours(1);

/// `nodes` nodes on a manual clock, with the longest call of a [`retrying`] cluster and its lease.
pub(crate) fn on_a_manual_clock(nodes: usize) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                op_timeout: Some(LONGEST_CALL),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        timing: Timing {
            heartbeat_interval: HEARTBEAT_THAT_RENEWS,
            lease_ttl: LEASE_TTL,
            ..Timing::default()
        },
        ..options(nodes)
    }
}

/// The retry the nodes of a [`retrying`] cluster apply: four attempts, a backoff of ten minutes doubling up to
/// half an hour with equal jitter, one redelivery, and a retry that prefers another responder.
pub(crate) fn retry_policy() -> RetrySpec {
    RetrySpec {
        max_attempts: 4,
        initial: FIRST_BACKOFF,
        multiplier: 2,
        max: Duration::from_mins(30),
        jitter: Jitter::Equal,
        max_redeliveries: Some(1),
        prefer_different_responder: Some(true),
    }
}

/// A cluster on a manual clock whose ops retry as `retry` says. `Orders/Create` retries on `NO_RESPONDERS`,
/// `RESPONDER_LOST` and `RESPONDER_FAILED`, as its contract says; the ops of the other contracts retry on
/// nothing.
pub(crate) fn retrying(nodes: usize, retry: RetrySpec) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                op_timeout: Some(LONGEST_CALL),
                retry: Some(retry),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        timing: Timing {
            heartbeat_interval: HEARTBEAT_THAT_RENEWS,
            lease_ttl: LEASE_TTL,
            ..Timing::default()
        },
        ..options(nodes)
    }
}

/// An `Orders/Create` call of `order_id`, which behaves as the order id scripts.
pub(crate) fn create_call(order_id: &str, timeout: Duration) -> Result<Call, Box<dyn Error>> {
    order_call(Orders::CREATE, order_id, timeout)
}

/// A call of `op`, one of the ops of `Orders` that take an order and answer with it, for `order_id`, which
/// behaves as the order id scripts.
pub(crate) fn order_call(
    op: &str,
    order_id: &str,
    timeout: Duration,
) -> Result<Call, Box<dyn Error>> {
    let request = example_contract::pb::CreateOrderRequest {
        order_id: order_id.to_owned(),
        sku: "A-1".to_owned(),
        quantity: 1,
    };
    Ok(Call::of(op.parse()?, request.encode_to_vec())
        .request_type("acme.orders.v1.CreateOrderRequest".to_owned())
        .timeout(CallTimeout::try_from(timeout)?))
}

/// The condition "this node does not answer `/readyz` with 200": a read that stalled is no answer, so it is not
/// the condition either, and the wait it feeds fails at its own bound.
pub(crate) fn not_ready(status: Result<Option<u16>, ostrel_e2e::wait::Stalled>) -> Option<()> {
    status
        .ok()
        .filter(|status| *status != Some(200))
        .map(|_not_200| ())
}

/// Waits until the node `node` has logged `message` with `field` set to `value`.
pub(crate) async fn until_logged(
    cluster: &Cluster,
    node: usize,
    what: &'static str,
    message: &str,
    field: &str,
    value: &str,
) -> Result<(), Box<dyn Error>> {
    ostrel_e2e::wait::until(what, GRACE, || async {
        cluster
            .node(node)
            .logs
            .says(message, field, value)
            .then_some(())
    })
    .await?;
    Ok(())
}
