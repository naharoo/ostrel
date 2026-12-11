//! The in-memory waiter of the node that admitted an at-most-once call, end to end: three nodes, each reaching
//! Redis through a relay of its own, on a manual clock that no scenario moves unless it says so.
//!
//! The wake of a registration is the registering node's listing of the calls waiting for the op, which it asks
//! for once the registration is written. A node's relay that holds from that listing lets the registration
//! through and keeps the wake from reaching any call, so that what dispatches the call is the waiter of the
//! admitting node, or, where the scenario advances the clock, the `Wait` reaper of a survivor. The recheck
//! interval is `RECHECK`, which the waiter's pass reads on real time and so is out of reach of every wait of
//! these scenarios; the `Wait` entry of the call is due only at the lease its waiter keeps.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_core::armed_waits::{KEEPALIVE_LABEL, instance_label};
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::reaper_passes::{longest_reaper_wait, passes_over};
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
/// The recheck interval of the nodes, and the poll interval of what waits on a call: the passes that read them
/// run on real time, so they are ten times the longest failure bound of this module away: the drain scenario's
/// `drain_timeout` of 8 s and `GRACE` of 10 s are 18 s, and ten times that is 180 s.
const RECHECK: Duration = Duration::from_mins(3);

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
            poll_interval: RECHECK,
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
fn is_the_wake_listing(command: &[u8]) -> bool {
    contains(command, b"$7\r\nEVALSHA\r\n") && contains(command, b"\r\n$7\r\nwaiting\r\n")
}

fn answered(completion: &Completion) -> bool {
    matches!(completion, Completion::Response(_))
}

/// The registration of a responder reaches the Backend, and the node that registered it asks to dispatch the
/// calls waiting for its ops and is held at the listing of them. The call of the admitting node is then
/// dispatched by its waiter alone: the wake cannot list it, the `Wait` entry is not due on the manual clock, and
/// the pass of the waiters is `RECHECK` away on real time.
#[tokio::test(flavor = "multi_thread")]
async fn the_waiter_of_the_admitting_node_alone_serves_an_at_most_once_call_when_a_responder_registers_elsewhere()
-> Test {
    let cluster = cluster_serving_shipping_with(three_relayed_nodes()).await?;
    let registering = relay(&cluster, 1)?;
    registering.hold_from_redis_command(is_the_wake_listing);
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

/// Moves the clock by `by` and answers once the `Wait` reaper of `node` has made two passes after it was asleep:
/// whatever was due at the move, a pass has had its chance to handle. The clock stands still between its
/// moves, so each pass needs a move, and a move reaches the reaper only while it sleeps: the first is made once
/// it sleeps, the second, by the longest wait of the reaper, once it sleeps again after the first pass. No node
/// reads either move, since one of them is held.
async fn moving_until_the_wait_reaper_passed_twice(
    cluster: &Cluster,
    node: usize,
    by: Duration,
) -> Test {
    let counted = ostrel_core::metrics::expiry_kind_label(ExpiryKind::Wait);
    let label = ostrel_core::armed_waits::reaper_label(ExpiryKind::Wait).to_string();
    let mut slept = cluster.until_asleep(node, &label).await?;
    let first = passes_over(&cluster.node(node).metrics().await?, counted) + 1;
    cluster.move_clock(by)?;
    slept = cluster.until_asleep_after(node, &label, slept).await?;
    until("the Wait reaper passing", GRACE, || async {
        let text = cluster.node(node).metrics().await.ok()?;
        (passes_over(&text, counted) >= first).then_some(())
    })
    .await?;
    cluster.move_clock(longest_reaper_wait(cluster.timing().reaper_interval))?;
    cluster.until_asleep_after(node, &label, slept).await?;
    until("the Wait reaper passing twice", GRACE, || async {
        let text = cluster.node(node).metrics().await.ok()?;
        (passes_over(&text, counted) > first).then_some(())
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
    registering.hold_from_redis_command(is_the_wake_listing);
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
    let drain_timeout = cluster.timing().drain_timeout;
    let admitting = cluster.nodes.first_mut().ok_or("the cluster has no node")?;
    match gone {
        Gone::Killed => {
            admitting.kill().await?;
        }
        Gone::Drained => {
            admitting.terminate()?;
            let exit = admitting.exited_within(drain_timeout + GRACE).await?;
            assert_eq!(exit.code(), Some(0), "{gone:?}");
        }
    }

    let responder = cluster.responder(1, "warehouse", 1)?;
    let registering = relay(&cluster, 1)?;
    bounded("the wake held", GRACE, registering.until_holding()).await?;
    let registered = cluster.redis.registrations(Orders::MOVE).await?;
    moving_until_the_wait_reaper_passed_twice(&cluster, 2, RECHECK + Duration::from_mins(1))
        .await?;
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

/// The commands a relay saw clients send, each of the commands a read returned on its own.
#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Vec<Vec<u8>>>>);

impl Seen {
    fn through(relay: &Proxy) -> Self {
        let seen = Self::default();
        let recording = seen.clone();
        relay.observe(move |chunk| {
            recording.commands().extend(
                ostrel_e2e::resp::commands(chunk)
                    .into_iter()
                    .map(<[u8]>::to_vec),
            );
        });
        seen
    }

    fn commands(&self) -> std::sync::MutexGuard<'_, Vec<Vec<u8>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn naming(&self, call_id: &str) -> usize {
        self.commands()
            .iter()
            .filter(|command| contains(command, call_id.as_bytes()))
            .count()
    }

    /// The start of the command that makes a call wait, up to and including the script it runs, as the first
    /// command naming `call_id` that makes a call wait shows it: seven words, the script by its hash first.
    fn wait_command_of(&self, call_id: &str) -> Option<Vec<u8>> {
        const START: &[u8] = b"*7\r\n$7\r\nEVALSHA\r\n$40\r\n";
        self.commands()
            .iter()
            .find(|command| command.starts_with(START) && contains(command, call_id.as_bytes()))
            .and_then(|command| command.get(..START.len() + 40))
            .map(<[u8]>::to_vec)
    }
}

/// A call starts waiting after the registration that makes a group usable was written and announced, so that the
/// membership notification of the registration reaches the admitting node while its call has no waiter, and the
/// wake of the registering node, held at its listing, never lists the call. The order is forced by two holds:
/// the relay of the admitting node holds its commands from the `Wait` of the call (found by the script of the
/// `Wait` of an earlier call, which is the first of its kind the relay saw), after the call has read the
/// membership and found none; and the relay of the registering node holds from the wake's listing. A second
/// call that waits for the same op from before holds the admitting node's waiter loop to account: the node
/// handled the notification once the relay sees a command naming the earlier call that it did not see before:
/// the wake reads the call after the loop listed the waiters of the op, and the call of this scenario has none
/// then. The stream of the party that waits on the earlier call reads it again at its keepalive, which the
/// scenario moves the clock to once the wake is held. The poll of that party and the pass of the waiters are
/// `RECHECK` away, and its `Wait` entry is not due on the manual clock. What dispatches the later call is the
/// recheck of the node after it started waiting.
///
/// The gate is the keepalive re-read of the earlier call's stream, which the notification is not needed for: the
/// relay of the admitting node holds every connection of that node from the `Wait`, so the node's own handling of
/// the notification can be neither seen nor finished while the call is held, and nothing orders it before the late
/// call begins to wait. If the handling follows, the handler lists the late call itself, so this scenario shows
/// that the late call is dispatched and not that the recheck dispatches it.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_that_starts_waiting_after_the_notification_of_a_registration_is_dispatched_by_the_recheck_of_its_node()
-> Test {
    let cluster = cluster_serving_shipping_with(three_relayed_nodes()).await?;
    let admitting = relay(&cluster, 0)?;
    let registering = relay(&cluster, 1)?;
    registering.hold_from_redis_command(is_the_wake_listing);
    let seen = Seen::through(admitting);
    let caller = cluster.client(0).await?;
    let earlier = accepted(
        &caller,
        move_call(&Behaviour::Answer, "earlier", LONGEST_CALL)?,
    )
    .await?;
    let earlier_id = earlier.call_id().to_string();
    until_in(&cluster, 2, earlier.call_id(), WireState::Waiting).await?;
    let wait_command = seen
        .wait_command_of(&earlier_id)
        .ok_or("the relay saw no command that made the first call wait")?;
    admitting.hold_redis_commands_from(move |command| command.starts_with(&wait_command));

    let admission = async {
        accepted(
            &caller,
            move_call(&Behaviour::Answer, "late", LONGEST_CALL)?,
        )
        .await
    };
    let driving = async {
        bounded(
            "the admission held at its wait",
            GRACE,
            admitting.until_holding(),
        )
        .await?;
        let before = seen.naming(&earlier_id);
        let responder = cluster.responder(1, "warehouse", 1)?;

        bounded("the wake held", GRACE, registering.until_holding()).await?;
        cluster
            .until_asleep(0, &instance_label(KEEPALIVE_LABEL, &earlier.call_id()))
            .await?;
        cluster.move_clock(cluster.keepalive_interval())?;
        until("the node handling the notification", GRACE, || async {
            (seen.naming(&earlier_id) > before).then_some(())
        })
        .await?;
        admitting.release();
        Ok::<_, Box<dyn std::error::Error>>(responder)
    };
    let (late, responder) = tokio::try_join!(admission, driving)?;
    until_in(&cluster, 2, late.call_id(), WireState::Queued).await?;
    registering.release();
    let late_completion = bounded("the call ending", GRACE, late.result()).await?;
    let earlier_completion = bounded("the earlier call ending", GRACE, earlier.result()).await?;

    assert!(answered(&late_completion), "{late_completion:?}");
    assert!(answered(&earlier_completion), "{earlier_completion:?}");
    for tag in ["late", "earlier"] {
        responder
            .exactly(&format!("started {}", Behaviour::Answer.order_id(tag)), 1)
            .await?;
    }
    Ok(())
}
