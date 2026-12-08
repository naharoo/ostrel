//! The in-memory waiter of the node that admitted an at-most-once call, end to end: three nodes, each reaching
//! Redis through a relay of its own, on a manual clock that no scenario moves unless it says so.
//!
//! The wake of a registration is the registering node's listing of the calls waiting for the op, which it asks
//! for once the registration is written. A node's relay that holds from that listing lets the registration
//! through and keeps the wake from reaching any call, so that what dispatches the call is the waiter of the
//! admitting node, or, where the scenario advances the clock, the `Wait` reaper of a survivor. The recheck
//! interval is two minutes, which the waiter's pass reads on real time and so is out of reach of every wait of
//! these scenarios; the `Wait` entry of the call is due only at the lease its waiter keeps.

use std::time::Duration;

use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::ostrel::gateway::v1::CallState as WireState;
use ostrel_sdk::Completion;

use crate::support::{
    LEASE_TTL, LONGEST_CALL, Test, accepted, cluster_serving_shipping_with, move_call, options,
};
use crate::waiting::until_in;

/// How long a call waits for a responder.
const WAIT: Duration = Duration::from_mins(10);
/// The recheck interval of the nodes: its real-time pass is at least ten times the longest failure bound away.
const RECHECK: Duration = Duration::from_mins(2);

fn three_relayed_nodes() -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                op_timeout: Some(LONGEST_CALL),
                wait_for_responder: Some(WAIT),
                ..ConfigOptions::default()
            },
            redis_relay: true,
            ..Extra::default()
        },
        timing: Timing {
            lease_ttl: LEASE_TTL,
            wait_recheck_interval: Some(RECHECK),
            ..Timing::default()
        },
        ..options(3)
    }
}

fn relay(cluster: &Cluster, node: usize) -> Result<&Proxy, String> {
    cluster
        .node(node)
        .redis_relay()
        .ok_or_else(|| format!("node {node} has no relay to Redis"))
}

fn contains(chunk: &[u8], needle: &[u8]) -> bool {
    chunk.windows(needle.len()).any(|window| window == needle)
}

/// The command of the wake: the script that lists the calls waiting for an op, which no other path of a node
/// sends, and which the registration it follows is not.
fn is_the_wake_listing(chunk: &[u8]) -> bool {
    contains(chunk, b"$7\r\nEVALSHA\r\n") && contains(chunk, b"\r\n$7\r\nwaiting\r\n")
}

fn answered(completion: &Completion) -> bool {
    matches!(completion, Completion::Response(_))
}

/// The registration of a responder reaches the Backend, and the node that registered it asks to dispatch the
/// calls waiting for its ops and is held at the listing of them. The call of the admitting node is then
/// dispatched by its waiter alone: the wake cannot list it, the `Wait` entry is not due on the manual clock, and
/// the pass of the waiters is two minutes away on real time.
#[tokio::test(flavor = "multi_thread")]
async fn the_waiter_of_the_admitting_node_alone_serves_an_at_most_once_call_when_a_responder_registers_elsewhere()
-> Test {
    let cluster = cluster_serving_shipping_with(three_relayed_nodes()).await?;
    let registering = relay(&cluster, 1)?;
    registering.hold_from(is_the_wake_listing);
    let caller = cluster.client(0).await?;
    let call = accepted(
        &caller,
        move_call(&Behaviour::Answer, "alone", LONGEST_CALL)?,
    )
    .await?;
    until_in(&cluster, 0, call.call_id(), WireState::Waiting).await?;

    let responder = cluster.responder(1, "warehouse", 1)?;
    bounded("the wake held", GRACE, registering.until_holding()).await?;
    until_in(&cluster, 2, call.call_id(), WireState::Queued).await?;
    registering.release();
    let completion = bounded("the call ending", GRACE, call.result()).await?;

    assert!(answered(&completion), "{completion:?}");
    responder
        .exactly(
            &format!("started {}", Behaviour::Answer.order_id("alone")),
            1,
        )
        .await?;
    Ok(())
}
