//! A call drawn to a group whose only Responder died inside its lease is selected a group again when no
//! registration of that group claims it within the claim grace, and ends in the live group, with the clock
//! stood still short of the lease.

use std::time::Duration;

use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::Completion;
use ostrel_testkit::example_contract::Orders;

use crate::support::{
    LEASE_TTL, LONGEST_CALL, Test, accepted, cluster_with, move_call, options, outcome_of,
    recorded, until_groups_serve,
};

/// Short enough that the heartbeat after the claim of the first call tells the Backend its Responder has no
/// credit left; the scenario waits for that and does not rely on it.
const HEARTBEAT: Duration = Duration::from_millis(200);
const CLAIM_GRACE: Duration = Duration::from_secs(5);
const A_SECOND_PAST_THE_GRACE: Duration = Duration::from_secs(6);

#[tokio::test(flavor = "multi_thread")]
async fn a_call_queued_in_a_group_whose_responder_died_in_its_lease_ends_ok_in_the_live_group_without_the_lease_passing()
-> Test {
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        timing: Timing {
            heartbeat_interval: HEARTBEAT,
            lease_ttl: LEASE_TTL,
            claim_grace: CLAIM_GRACE,
            ..Timing::default()
        },
        ..options(1)
    })
    .await?;
    let caller = cluster.client(0).await?;
    let mut live = cluster.responder(0, "live", 1)?;
    until_groups_serve(&cluster, Orders::MOVE, &["live"]).await?;
    let gate = Behaviour::Gate("live-held".to_owned());
    let held_order = gate.order_id("holder");
    let _held = accepted(&caller, move_call(&gate, "holder", LONGEST_CALL)?).await?;
    live.event(
        "the handler starting",
        &format!("started {held_order}"),
        GRACE,
    )
    .await?;
    let mut doomed = cluster.responder(0, "doomed", 2)?;
    until_groups_serve(&cluster, Orders::MOVE, &["doomed", "live"]).await?;
    let seen = std::sync::Mutex::new(String::new());
    let advertised = until(
        "the live group advertising no credit and the doomed one two",
        GRACE,
        || async {
            let mut credits: Vec<_> = cluster
                .redis
                .registrations(Orders::MOVE)
                .await
                .ok()?
                .into_iter()
                .map(|registration| registration.credits)
                .collect();
            credits.sort_unstable();
            *seen.lock().ok()? = format!("{credits:?}");
            (credits == [0, 2]).then_some(())
        },
    )
    .await;
    if let Err(stalled) = advertised {
        let last = seen
            .lock()
            .map_or_else(|_poisoned| String::new(), |last| last.clone());
        return Err(format!("{stalled}; the credits advertised were {last}").into());
    }
    doomed.kill().await?;

    let stranded = accepted(
        &caller,
        move_call(&Behaviour::Answer, "stranded", LONGEST_CALL)?,
    )
    .await?;
    let stranded_id = stranded.call_id();
    until(
        "the call waiting in the queue of the doomed group",
        GRACE,
        || async {
            let queues = cluster
                .redis
                .keys(&format!("*q:{}:doomed", Orders::MOVE))
                .await
                .ok()?;
            (!queues.is_empty()).then_some(())
        },
    )
    .await?;
    live.release("live-held").await?;
    until(
        "the live group's own registration advertising its credit again, the doomed one still its two",
        GRACE,
        || async {
            let mut credits: Vec<_> = cluster
                .redis
                .registrations(Orders::MOVE)
                .await
                .ok()?
                .into_iter()
                .map(|registration| registration.credits)
                .collect();
            credits.sort_unstable();
            (credits == [1, 2]).then_some(())
        },
    )
    .await?;

    cluster.advance_clock(A_SECOND_PAST_THE_GRACE).await?;
    cluster
        .until_reapers_passed(ostrel_backend::types::ExpiryKind::Queue)
        .await?;
    let completion = bounded("the call ending", GRACE, stranded.result()).await?;

    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    let status = recorded(&cluster, 0, stranded_id).await?;
    assert_eq!(
        outcome_of(&status)?.attempts,
        1,
        "the move is the same attempt, not a retry"
    );
    live.exactly(
        &format!("started {}", Behaviour::Answer.order_id("stranded")),
        1,
    )
    .await?;
    let now = cluster.backend_micros()?;
    let live_leases = cluster
        .redis
        .registrations(Orders::MOVE)
        .await?
        .into_iter()
        .filter(|registration| registration.is_live_at(now))
        .count();
    assert_eq!(
        live_leases, 2,
        "the doomed registration's lease is still live: it was the reselection, not the lease, that moved the call"
    );
    Ok(())
}
