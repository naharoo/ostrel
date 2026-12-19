//! The eighth milestone, end to end: a call whose caller and Responder are served by one node is dispatched and
//! claimed in one Backend step and answered by the node's own wake, and nothing else about the call changes.
//!
//! Run it with `just demo`, which runs it after the seventh milestone's demo. It starts a Redis container and two
//! nodes, pushes the example contracts, and serves `Invoices/Issue` with a Responder process on node 1. Then:
//!
//! 1. three calls admitted on node 1, which holds the Responder's registration, are each dispatched and claimed
//!    in the combined step: node 1 counts three local dispatches, none remote, and asked its Backend for no plain
//!    `dispatch`;
//! 2. a call admitted on node 0, which holds no registration, is queued and claimed as ever: node 0 counts one
//!    remote dispatch and no local one;
//! 3. the call dispatched locally is a call like any other: node 0 reads it back by its call id and finds its
//!    result;
//! 4. the hit rate the counters give is three in four.
//!
//! Every step asserts what it prints and ends the demo with a non-zero exit when it differs.
//!
//! What the demo does not show runs by itself: the order of a queue the combined step never jumps, the caller
//! woken by its node with the notification dropped, and the death of the serving node are the scenarios of
//! `m8_acceptance` in `just e2e`.

use std::error::Error;
use std::path::Path;
use std::time::Duration;

use ostrel_contract_fixtures::billing_contract::{self, Invoices};
use ostrel_contract_fixtures::example_contract;
use ostrel_e2e::cluster::{ClaimsSettled, Cluster, ClusterOptions};
use ostrel_e2e::metrics::{parse, sum};
use ostrel_e2e::wait::GRACE;
use ostrel_sdk::{Attachment, Call, CallHandle, CallTimeout, Client, Completion, StatusRead};
use prost::Message as _;

const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const CREDITS: u32 = 8;
const ADMITTING: usize = 0;
const SERVING: usize = 1;

type Failure = Box<dyn Error>;

#[tokio::main]
async fn main() -> Result<(), Failure> {
    let cluster = started_cluster().await?;
    say(
        "starting a Responder of eight credits on node 1, which claims for it only when asked: a grant, a wake",
    );
    let responder = cluster.responder(SERVING, "warehouse", CREDITS)?;
    let local_caller = cluster.client(SERVING).await?;
    let remote_caller = cluster.client(ADMITTING).await?;
    responder.until_ready(GRACE).await?;
    cluster.until_credits_advertised(Invoices::ISSUE, 1).await?;
    let settled = cluster
        .until_claims_settled(SERVING, Invoices::ISSUE, CREDITS, &ClaimsSettled::default())
        .await?;
    cluster.until_serving(&local_caller).await?;
    let mut settled = cluster
        .until_claims_settled(SERVING, Invoices::ISSUE, CREDITS, &settled)
        .await?;

    let started_1 = dispatched(&cluster, SERVING).await?;
    let started_0 = dispatched(&cluster, ADMITTING).await?;
    say("three calls through node 1, which holds the registration");
    let mut first = None;
    for number in 1..=3 {
        let order = format!("local-{number}");
        let handle = accepted(&local_caller, issue(&order)?).await?;
        let call_id = handle.call_id();
        let invoice = invoice_of(handle).await?;
        say(&format!("  {order}: {call_id}, invoice {invoice}"));
        first.get_or_insert((call_id, invoice));
        settled = cluster
            .until_claims_settled(SERVING, Invoices::ISSUE, CREDITS, &settled)
            .await?;
    }
    let (local_id, local_invoice) = first.ok_or("no call was made")?;
    let node_1 = dispatched(&cluster, SERVING).await?.since(&started_1);
    say(&format!(
        "node 1 counted {} local and {} remote dispatches, and asked its Backend for {} combined steps and {} plain dispatches",
        node_1.local, node_1.remote, node_1.combined, node_1.plain
    ));
    require(
        (node_1.local, node_1.remote, node_1.combined, node_1.plain) == (3.0, 0.0, 3.0, 0.0),
        "node 1 was to dispatch its three calls in the combined step",
    )?;

    say("one call through node 0, which holds no registration");
    let order = "remote-1";
    let handle = accepted(&remote_caller, issue(order)?).await?;
    let invoice = invoice_of(handle).await?;
    say(&format!("  {order}: invoice {invoice}"));
    let node_0 = dispatched(&cluster, ADMITTING).await?.since(&started_0);
    say(&format!(
        "node 0 counted {} local and {} remote dispatches, and asked its Backend for {} combined steps and {} plain dispatches",
        node_0.local, node_0.remote, node_0.combined, node_0.plain
    ));
    require(
        (node_0.local, node_0.remote, node_0.combined, node_0.plain) == (0.0, 1.0, 0.0, 1.0),
        "node 0 was to queue its call",
    )?;

    say("reading the first local call back through node 0");
    let status = remote_caller
        .call_status(local_id, StatusRead::WithResult)
        .await?;
    let read = match status.completion() {
        Some(Completion::Response(payload)) => {
            billing_contract::pb::Invoice::decode(payload.as_slice())?.number
        }
        other => return Err(format!("the call read back as {other:?}").into()),
    };
    say(&format!("  {:?}, invoice {read}", status.state()));
    require(
        read == local_invoice,
        "the result read through the other node was to be the one the caller got",
    )?;

    let local = node_1.local + node_0.local;
    let total = local + node_1.remote + node_0.remote;
    say(&format!(
        "the hit rate of the steering: {local} of {total} calls were dispatched locally"
    ));
    require(
        (local, total) == (3.0, 4.0),
        "three of the four calls were to be local",
    )?;
    say("done");
    Ok(())
}

/// What a node counted of the calls it dispatched for `Invoices/Issue`, and the Backend requests that dispatched
/// them.
struct Dispatches {
    local: f64,
    remote: f64,
    combined: f64,
    plain: f64,
}

impl Dispatches {
    /// What was counted after `earlier` was read: the readiness probe of the cluster is a call too.
    fn since(self, earlier: &Self) -> Self {
        Self {
            local: self.local - earlier.local,
            remote: self.remote - earlier.remote,
            combined: self.combined - earlier.combined,
            plain: self.plain - earlier.plain,
        }
    }
}

async fn dispatched(cluster: &Cluster, node: usize) -> Result<Dispatches, Failure> {
    let samples = parse(&cluster.node(node).metrics().await?);
    let op = [("op", Invoices::ISSUE)];
    let requests = |method: &'static str| {
        sum(
            &samples,
            "ostrel_backend_requests_seconds_count",
            &[("method", method)],
        )
    };
    Ok(Dispatches {
        local: sum(&samples, "ostrel_dispatch_local_total", &op),
        remote: sum(&samples, "ostrel_dispatch_remote_total", &op),
        combined: requests("dispatch_and_claim"),
        plain: requests("dispatch"),
    })
}

async fn started_cluster() -> Result<Cluster, Failure> {
    let target = std::env::current_exe()?
        .parent()
        .and_then(Path::parent)
        .ok_or("the demo does not run from a target directory")?
        .to_path_buf();
    say("starting Redis and two nodes");
    let options = ClusterOptions::new(
        path_text(&target.join("ostrel-e2e-node"))?,
        path_text(&target.join("ostrel-e2e-responder"))?,
        2,
    )
    .claiming_only_when_asked();
    let cluster = Cluster::start(options).await?;
    for (package, descriptor_set) in [
        (example_contract::PACKAGE, example_contract::DESCRIPTOR_SET),
        ("acme.billing.v1", billing_contract::DESCRIPTOR_SET),
    ] {
        let pushed = cluster.push_everywhere(0, package, descriptor_set).await?;
        say(&format!("  {package}: HTTP {}", pushed.status));
        require(pushed.status == 200, "the contract was not accepted")?;
    }
    Ok(cluster)
}

async fn invoice_of(handle: CallHandle) -> Result<String, Failure> {
    match handle.result().await {
        Completion::Response(payload) => {
            Ok(billing_contract::pb::Invoice::decode(payload.as_slice())?.number)
        }
        other @ (Completion::Declared(_) | Completion::Failed(_)) => {
            Err(format!("the call ended {other:?}").into())
        }
    }
}

fn issue(order_id: &str) -> Result<Call, Failure> {
    let request = billing_contract::pb::IssueRequest {
        order_id: order_id.to_owned(),
    };
    Ok(Call::of(Invoices::ISSUE.parse()?, request.encode_to_vec())
        .request_type("acme.billing.v1.IssueRequest".to_owned())
        .timeout(CallTimeout::try_from(CALL_TIMEOUT)?))
}

async fn accepted(client: &Client, call: Call) -> Result<CallHandle, Failure> {
    match client.start(call).await {
        Ok(Attachment::Running(handle)) => Ok(handle),
        Ok(Attachment::Ended(completion)) => {
            Err(format!("the call ended before it was accepted: {completion:?}").into())
        }
        Err(failure) => Err(format!("the call was not accepted: {failure:?}").into()),
    }
}

fn require(holds: bool, what: &str) -> Result<(), Failure> {
    if holds { Ok(()) } else { Err(what.into()) }
}

fn path_text(path: &Path) -> Result<&str, Failure> {
    path.to_str().ok_or_else(|| "a path is not text".into())
}

#[expect(
    clippy::print_stdout,
    reason = "the demo tells its story on standard output"
)]
fn say(line: &str) {
    println!("{line}");
}
