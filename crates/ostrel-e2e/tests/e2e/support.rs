//! What scenarios share: starting a cluster, scripting calls, reading outcomes.

use std::error::Error;
use std::time::Duration;

use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::metrics;
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{
    CallStatus, Executed as WireExecuted, GetCallRequest, Outcome, OutcomeCode as WireCode,
};
use ostrel_sdk::{Attachment, Call, CallHandle, CallTimeout, Client, Completion, Failure};
use ostrel_testkit::billing_contract::{self, Invoices};
use ostrel_testkit::example_contract::{self, Orders};
use ostrel_testkit::shipping_contract::{Shipments, pb as shipping};
use prost::Message as _;

pub(crate) type Test = Result<(), Box<dyn Error>>;

const NODE_BINARY: &str = env!("CARGO_BIN_EXE_ostrel-e2e-node");
const RESPONDER_BINARY: &str = env!("CARGO_BIN_EXE_ostrel-e2e-responder");

/// The package of the billing contract, which the testkit does not name.
pub(crate) const BILLING_PACKAGE: &str = "acme.billing.v1";

pub(crate) fn options(nodes: usize) -> ClusterOptions {
    ClusterOptions::new(NODE_BINARY, RESPONDER_BINARY, nodes)
}

/// A cluster of `nodes` nodes with the orders and billing contracts pushed and served on every node.
pub(crate) async fn cluster_serving_contracts(nodes: usize) -> Result<Cluster, Box<dyn Error>> {
    cluster_with(options(nodes)).await
}

pub(crate) async fn cluster_with(options: ClusterOptions) -> Result<Cluster, Box<dyn Error>> {
    let cluster = Cluster::start(options).await?;
    for (package, descriptor_set) in [
        (example_contract::PACKAGE, example_contract::DESCRIPTOR_SET),
        (BILLING_PACKAGE, billing_contract::DESCRIPTOR_SET),
    ] {
        let pushed = cluster.push_everywhere(0, package, descriptor_set).await?;
        assert_eq!(pushed.status, 200, "{package}: {:?}", pushed.body);
    }
    Ok(cluster)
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
            ostrel_testkit::shipping_contract::PACKAGE,
            ostrel_testkit::shipping_contract::DESCRIPTOR_SET,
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

pub(crate) async fn written(cluster: &Cluster) -> Result<Written, Box<dyn Error>> {
    let mut admitted = 0.0;
    let mut ended = 0.0;
    for node in &cluster.nodes {
        let samples = metrics::parse(&node.metrics().await?);
        admitted += metrics::sum(&samples, "ostrel_admission_duration_seconds_count", &[]);
        ended += metrics::sum(&samples, "ostrel_calls_total", &[]);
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
