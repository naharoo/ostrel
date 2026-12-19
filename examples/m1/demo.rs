//! The first milestone, end to end: a caller, three nodes on Redis, and a responder.
//!
//! Run it with `just demo`, which runs the second milestone's demo after it. It starts a Redis container and three `ostrel serve` processes, pushes the example
//! contracts, serves them from a responder process, calls through one node while the responder is on another,
//! reads the call back, cancels a second call and reads the counters the nodes keep.

use std::error::Error;
use std::path::Path;
use std::time::Duration;

use ostrel_contract_fixtures::billing_contract::{self, Invoices};
use ostrel_contract_fixtures::example_contract::{self, Orders};
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::metrics::{parse, sum};
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::{Attachment, Call, CallTimeout, CancelReason, Client, Completion, StatusRead};
use prost::Message as _;

const CALL_TIMEOUT: Duration = Duration::from_secs(30);

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let cluster = started_cluster().await?;
    say("starting a responder that reaches the cluster through node 1");
    let responder = cluster.responder(1, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;

    say("calling Invoices/Issue through node 0");
    let handle = accepted(&caller, issue("order-1")?).await?;
    let call_id = handle.call_id();
    say(&format!("  accepted as {call_id}"));
    match handle.result().await {
        Completion::Response(payload) => say(&format!(
            "  invoice {}",
            billing_contract::pb::Invoice::decode(payload.as_slice())?.number
        )),
        other @ (Completion::Declared(_) | Completion::Failed(_)) => {
            return Err(format!("the call ended {other:?}").into());
        }
    }
    let status = caller.call_status(call_id, StatusRead::WithResult).await?;
    say(&format!(
        "GetCall through node 0 says the call is {:?}, with {} stored",
        status.state(),
        if status.completion().is_some() {
            "its result"
        } else {
            "no result"
        }
    ));
    say(&format!(
        "the responder process handled it exactly once: {:?}",
        responder.events.lines()
    ));

    cancelled_while_running(&caller, &responder).await?;

    say("the calls the nodes counted that ended OK:");
    let mut total = 0.0;
    for node in &cluster.nodes {
        total += sum(
            &parse(&node.metrics().await?),
            "ostrel_calls_total",
            &[("outcome", "OK")],
        );
    }
    say(&format!("  ostrel_calls_total{{outcome=\"OK\"}} {total}"));
    Ok(())
}

async fn started_cluster() -> Result<Cluster, Box<dyn Error>> {
    let target = std::env::current_exe()?
        .parent()
        .and_then(Path::parent)
        .ok_or("the demo does not run from a target directory")?
        .to_path_buf();
    say("starting Redis and three nodes");
    let cluster = Cluster::start(ClusterOptions::new(
        path_text(&target.join("ostrel-e2e-node"))?,
        path_text(&target.join("ostrel-e2e-responder"))?,
        3,
    ))
    .await?;
    for node in &cluster.nodes {
        say(&format!("  node serving on {}", node.data_endpoint()));
    }
    say("pushing the orders and billing contracts through node 0");
    for (package, descriptor_set) in [
        (example_contract::PACKAGE, example_contract::DESCRIPTOR_SET),
        ("acme.billing.v1", billing_contract::DESCRIPTOR_SET),
    ] {
        let pushed = cluster.push_everywhere(0, package, descriptor_set).await?;
        say(&format!(
            "  {package}: HTTP {} {}",
            pushed.status, pushed.body
        ));
    }
    Ok(cluster)
}

async fn cancelled_while_running(
    caller: &Client,
    responder: &ResponderProcess,
) -> Result<(), Box<dyn Error>> {
    say("calling Orders/Move, which the responder holds, and cancelling it");
    let held = Behaviour::Hang.order_id("order-2");
    let request = example_contract::pb::CancelOrderRequest {
        order_id: held.clone(),
    };
    let handle = accepted(
        caller,
        Call::of(Orders::MOVE.parse()?, request.encode_to_vec())
            .request_type("acme.orders.v1.CancelOrderRequest".to_owned())
            .timeout(CallTimeout::try_from(CALL_TIMEOUT)?),
    )
    .await?;
    responder
        .event(
            "the handler starting",
            &format!("started {held}"),
            Duration::from_secs(10),
        )
        .await?;
    let cancelled = handle
        .cancel(CancelReason::try_from(
            "the demo changed its mind".to_owned(),
        )?)
        .await?;
    say(&format!(
        "  cancel answered with the call {:?}",
        cancelled.state()
    ));
    say(&format!("  the call ended {:?}", handle.result().await));
    Ok(())
}

fn issue(order_id: &str) -> Result<Call, Box<dyn Error>> {
    let request = billing_contract::pb::IssueRequest {
        order_id: order_id.to_owned(),
    };
    Ok(Call::of(Invoices::ISSUE.parse()?, request.encode_to_vec())
        .request_type("acme.billing.v1.IssueRequest".to_owned())
        .timeout(CallTimeout::try_from(CALL_TIMEOUT)?))
}

async fn accepted(client: &Client, call: Call) -> Result<ostrel_sdk::CallHandle, Box<dyn Error>> {
    match client.start(call).await {
        Ok(Attachment::Running(handle)) => Ok(handle),
        Ok(Attachment::Ended(completion)) => {
            Err(format!("the call ended before it was accepted: {completion:?}").into())
        }
        Err(failure) => Err(format!("the call was not accepted: {failure:?}").into()),
    }
}

fn path_text(path: &Path) -> Result<&str, Box<dyn Error>> {
    path.to_str().ok_or_else(|| "a path is not text".into())
}

#[expect(
    clippy::print_stdout,
    reason = "the demo tells its story on standard output"
)]
fn say(line: &str) {
    println!("{line}");
}
