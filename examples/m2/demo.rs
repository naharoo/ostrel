//! The second milestone, end to end: an idempotent at-least-once call that survives the death of its Responder,
//! and a call over an exact quota that is told when to come back.
//!
//! Run it with `just demo`, which runs it after the first milestone's demo. It starts a Redis container and two `ostrel serve` processes with a short lease
//! on real time, then:
//!
//! 1. calls `Orders/Create` with an idempotency key on a Responder that holds it, kills that Responder, waits
//!    for the call to be redelivered to a second Responder and to end `OK`, then sends the same key again and
//!    shows the second Responder did not run the handler a second time;
//! 2. calls `Orders/Move` twice under an exact rate quota of one call: the second is `THROTTLED` and the demo
//!    prints the `retry_after` it was told.

use std::error::Error;
use std::path::Path;
use std::time::Duration;

use ostrel_contract_fixtures::billing_contract;
use ostrel_contract_fixtures::example_contract::{self, Orders, pb};
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::{Attachment, Call, CallTimeout, Client, Completion, OutcomeCode};
use prost::Message as _;

const CALL_TIMEOUT: Duration = Duration::from_secs(60);
const LEASE: Duration = Duration::from_secs(6);
const MOVE_QUOTA: &str = "quotas:\n  - name: move-rate\n    ops: [\"acme.orders.v1.Orders/Move\"]\n    \
                          kind: rate\n    key: \"client.id\"\n    rate_per_second: 0.1\n    burst: 1\n    \
                          mode: exact\n";

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let cluster = started_cluster().await?;
    let caller = cluster.client(0).await?;
    survived_a_killed_responder(&cluster, &caller).await?;
    told_when_to_come_back(&cluster, &caller).await?;
    Ok(())
}

async fn survived_a_killed_responder(
    cluster: &Cluster,
    caller: &Client,
) -> Result<(), Box<dyn Error>> {
    say(
        "starting a Responder on node 1 and calling Orders/Create with the idempotency key of its order",
    );
    let mut lost = cluster.responder(1, "warehouse", 1)?;
    lost.until_ready(GRACE).await?;
    cluster.until_serving(caller).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("order-1");
    let started = format!("started {order}");
    let handle = accepted(caller, create(&order)?).await?;
    let call_id = handle.call_id();
    say(&format!("  accepted as {call_id}"));
    lost.event("the first attempt starting", &started, GRACE)
        .await?;

    say("starting a second Responder, then killing the first while it holds the call");
    let mut standby = cluster.responder(0, "warehouse", 1)?;
    standby.until_ready(GRACE).await?;
    lost.kill().await?;
    say(&format!(
        "waiting for the lease of {LEASE:?} to end and the call to be redelivered"
    ));
    let Timing {
        lease_ttl,
        reaper_interval,
        ..
    } = cluster.timing();
    // The lease runs on real time here: the attempt is redelivered once the lease ended and a reaper pass claimed it.
    let redelivery_bound = lease_ttl + reaper_interval + GRACE;
    standby
        .event(
            "the redelivered attempt starting",
            &started,
            redelivery_bound,
        )
        .await?;
    standby.release("held").await?;
    match bounded("the call ending", GRACE, handle.result()).await? {
        Completion::Response(payload) => say(&format!(
            "  the call ended OK with order {}",
            pb::CreateOrderResponse::decode(payload.as_slice())?.order_id
        )),
        other @ (Completion::Declared(_) | Completion::Failed(_)) => {
            return Err(format!("the call ended {other:?}").into());
        }
    }

    say("sending the same key again");
    match caller.start(create(&order)?).await {
        Ok(Attachment::Ended(Completion::Response(payload))) => say(&format!(
            "  the same result again, order {}",
            pb::CreateOrderResponse::decode(payload.as_slice())?.order_id
        )),
        Ok(Attachment::Running(again)) => {
            let again_id = again.call_id();
            match bounded("the duplicate ending", GRACE, again.result()).await? {
                Completion::Response(payload) => say(&format!(
                    "  attached to {again_id}, which ended with the same order {}",
                    pb::CreateOrderResponse::decode(payload.as_slice())?.order_id
                )),
                other @ (Completion::Declared(_) | Completion::Failed(_)) => {
                    return Err(format!("the duplicate ended {other:?}").into());
                }
            }
        }
        other => return Err(format!("the same key was answered {other:?}").into()),
    }
    standby.release("held").await?;
    lost.exactly(&started, 1).await?;
    standby.exactly(&started, 1).await?;
    say("the handler started exactly once on each Responder, so never a second time on the second");
    Ok(())
}

async fn told_when_to_come_back(cluster: &Cluster, caller: &Client) -> Result<(), Box<dyn Error>> {
    say(
        "calling Orders/Move twice under an exact quota of one call, refilling at one every ten seconds",
    );
    let mover = cluster.responder(0, "warehouse", 2)?;
    mover.until_ready(GRACE).await?;
    for number in 1..=2 {
        let request = pb::CancelOrderRequest {
            order_id: Behaviour::Answer.order_id(&format!("move-{number}")),
        };
        say(&format!("  sending call {number}"));
        let call = Call::of(Orders::MOVE.parse()?, request.encode_to_vec())
            .request_type("acme.orders.v1.CancelOrderRequest".to_owned())
            .timeout(CallTimeout::try_from(CALL_TIMEOUT)?);
        match bounded("the move ending", GRACE, caller.call(call)).await? {
            Completion::Response(_) => say(&format!("  call {number} ended OK")),
            Completion::Failed(failure) if failure.code() == OutcomeCode::Throttled => {
                say(&format!(
                    "  call {number} was THROTTLED, retry_after {:?}",
                    failure.retry_after()
                ));
            }
            other @ (Completion::Declared(_) | Completion::Failed(_)) => {
                return Err(format!("call {number} ended {other:?}").into());
            }
        }
    }
    Ok(())
}

async fn started_cluster() -> Result<Cluster, Box<dyn Error>> {
    let target = std::env::current_exe()?
        .parent()
        .and_then(Path::parent)
        .ok_or("the demo does not run from a target directory")?
        .to_path_buf();
    say("starting Redis and two nodes with a lease of six seconds");
    let mut options = ClusterOptions::new(
        path_text(&target.join("ostrel-e2e-node"))?,
        path_text(&target.join("ostrel-e2e-responder"))?,
        2,
    );
    options.extra = Extra {
        options: ConfigOptions {
            op_timeout: Some(CALL_TIMEOUT),
            ..ConfigOptions::default()
        },
        sections: vec![MOVE_QUOTA.to_owned()],
        ..Extra::default()
    };
    options.timing = Timing {
        heartbeat_interval: Duration::from_secs(1),
        lease_ttl: LEASE,
        ..Timing::default()
    };
    let cluster = Cluster::start(options).await?;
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

fn create(order_id: &str) -> Result<Call, Box<dyn Error>> {
    let request = pb::CreateOrderRequest {
        order_id: order_id.to_owned(),
        sku: "A-1".to_owned(),
        quantity: 1,
    };
    Ok(Call::of(Orders::CREATE.parse()?, request.encode_to_vec())
        .request_type("acme.orders.v1.CreateOrderRequest".to_owned())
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
