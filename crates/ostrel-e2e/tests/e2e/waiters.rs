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

use ostrel_backend::types::ExpiryKind;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::reaper_passes::passes_over;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, OutcomeCode as WireCode,
};
use ostrel_sdk::Completion;
use ostrel_testkit::example_contract::Orders;

use crate::support::{
    LEASE_TTL, LONGEST_CALL, Test, accepted, cluster_serving_shipping_with, move_call, options,
    outcome_of, recorded, triple,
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

/// Answers once the `Wait` reaper of `node` has made two passes that began after this was called, the first of
/// which may have claimed before it: whatever was due then, a pass has had its chance to handle.
async fn until_the_wait_reaper_passed_twice(cluster: &Cluster, node: usize) -> Test {
    let label = ostrel_core::metrics::expiry_kind_label(ExpiryKind::Wait);
    let wanted = passes_over(&cluster.node(node).metrics().await?, label) + 2;
    until("the Wait reaper passing twice", GRACE, || async {
        let text = cluster.node(node).metrics().await.ok()?;
        (passes_over(&text, label) >= wanted).then_some(())
    })
    .await?;
    Ok(())
}

/// How the node that admitted the call goes away.
#[derive(Debug, Clone, Copy)]
enum Gone {
    Killed,
    Drained,
}

/// The node that admitted an at-most-once call is gone before a responder registers on another node, whose wake
/// is held at its listing. Nothing then serves the call: the registration is in the Backend, and the call is
/// still waiting by the Backend's record, read through the third node, after the manual clock passed one recheck
/// interval and the `Wait` reaper of that node passed twice. The call is served once the clock passes the lease
/// its waiter kept on the `Wait` entry (two recheck intervals), by that reaper, the one survivor whose Backend
/// commands are not held.
async fn a_survivor_serves_the_call_of_an_admitting_node_that_is_gone(gone: Gone) -> Test {
    let mut cluster = cluster_serving_shipping_with(three_relayed_nodes()).await?;
    let registering = relay(&cluster, 1)?;
    registering.hold_from(is_the_wake_listing);
    let caller = cluster.client(0).await?;
    let call = accepted(
        &caller,
        move_call(&Behaviour::Answer, "orphaned", LONGEST_CALL)?,
    )
    .await?;
    let call_id = call.call_id();
    until_in(&cluster, 2, call_id, WireState::Waiting).await?;
    drop(call);
    drop(caller);
    match gone {
        Gone::Killed => {
            cluster.nodes[0].kill().await?;
        }
        Gone::Drained => {
            cluster.nodes[0].terminate()?;
            let drain_timeout = cluster.timing().drain_timeout;
            let exit = cluster.nodes[0]
                .exited_within(drain_timeout + GRACE)
                .await?;
            assert_eq!(exit.code(), Some(0), "{gone:?}");
        }
    }

    let responder = cluster.responder(1, "warehouse", 1)?;
    let registering = relay(&cluster, 1)?;
    bounded("the wake held", GRACE, registering.until_holding()).await?;
    let registered = cluster.redis.registrations(Orders::MOVE).await?;
    cluster.move_clock(RECHECK + Duration::from_mins(1))?;
    until_the_wait_reaper_passed_twice(&cluster, 2).await?;
    let before = recorded(&cluster, 2, call_id).await?.state();
    cluster.move_clock(RECHECK)?;
    until_in(&cluster, 2, call_id, WireState::Queued).await?;
    registering.release();
    until_in(&cluster, 2, call_id, WireState::Completed).await?;

    assert_eq!(registered.len(), 1, "{registered:?}");
    assert_eq!(before, WireState::Waiting, "{gone:?}");
    let status = recorded(&cluster, 2, call_id).await?;
    assert_eq!(
        triple(outcome_of(&status)?),
        (WireCode::Ok, WireExecuted::Yes, ""),
        "{gone:?}"
    );
    responder
        .exactly(
            &format!("started {}", Behaviour::Answer.order_id("orphaned")),
            1,
        )
        .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_call_of_an_admitting_node_that_was_killed_waits_for_the_lapse_of_its_lease_and_is_then_dispatched_once_by_a_survivors_reaper()
-> Test {
    a_survivor_serves_the_call_of_an_admitting_node_that_is_gone(Gone::Killed).await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_call_of_an_admitting_node_that_drained_is_not_handed_over_and_a_survivors_reaper_dispatches_it_once_the_lease_lapsed()
-> Test {
    a_survivor_serves_the_call_of_an_admitting_node_that_is_gone(Gone::Drained).await
}
