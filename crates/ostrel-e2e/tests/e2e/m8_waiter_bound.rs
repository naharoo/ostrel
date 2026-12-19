//! The bound of one wake of the waiters: a registration's wake dispatches the calls waiting for the op a page at
//! a time and stops after ten pages of a hundred, so that of a thousand and one calls waiting for a Responder a
//! thousand are dispatched by the wake and the last by the `Wait` reaper of a survivor, once the lease the
//! killed admitting node's waiter kept on the entry has lapsed.

use std::sync::atomic::{AtomicUsize, Ordering};

use futures_util::StreamExt as _;
use ostrel_contract_fixtures::example_contract::Orders;
use ostrel_core::armed_waits::WAKES_REQUESTED;
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;

use crate::admin_writes::calls_listed_through;
use crate::support::{LONGEST_CALL, Test, accepted, cluster_serving_shipping_with, move_call};
use crate::waiters::{RECHECK, moving_until_the_wait_reaper_passed_twice, three_relayed_nodes};

/// What one wake reads: ten pages of a hundred calls.
const ONE_WAKE: usize = 1_000;
const WAITING: usize = ONE_WAKE + 1;
/// Calls admitted at once, so that a thousand admissions take seconds.
const ADMITTING_AT_ONCE: usize = 32;

/// The calls in `state`, read through node 1, which no scenario kills.
async fn listed(cluster: &Cluster, state: &str) -> Result<usize, Box<dyn std::error::Error>> {
    calls_listed_through(cluster, 1, &format!("state={state}&op={}", Orders::MOVE)).await
}

#[tokio::test(flavor = "multi_thread")]
async fn one_wake_dispatches_a_thousand_waiting_calls_and_leaves_the_thousand_and_first_to_the_reaper_of_a_survivor()
-> Test {
    let mut cluster = cluster_serving_shipping_with(three_relayed_nodes()).await?;
    let caller = cluster.client(0).await?;
    let admitted = AtomicUsize::new(0);
    let admitting = futures_util::stream::iter(0..WAITING).map(|number| {
        let (caller, admitted) = (&caller, &admitted);
        async move {
            let call = move_call(&Behaviour::Answer, &format!("bound-{number}"), LONGEST_CALL)?;
            // The handle is let go at once: a call a caller lets go of stays where it is, and a connection
            // carries no more live streams than a thousand.
            drop(accepted(caller, call).await?);
            admitted.fetch_add(1, Ordering::SeqCst);
            Ok::<(), Box<dyn std::error::Error>>(())
        }
    });
    bounded("the thousand and one admissions", GRACE * 12, async {
        admitting
            .buffer_unordered(ADMITTING_AT_ONCE)
            .collect::<Vec<_>>()
            .await
            .into_iter()
            .collect::<Result<Vec<()>, _>>()
    })
    .await
    .map_err(|stalled| {
        format!(
            "{stalled}; {} of {WAITING} calls were admitted",
            admitted.load(Ordering::SeqCst)
        )
    })??;
    until("every call waiting", GRACE * 6, || async {
        (listed(&cluster, "WAITING").await.ok()? == WAITING).then_some(())
    })
    .await?;
    drop(caller);
    cluster.nodes.first_mut().ok_or("no node")?.kill().await?;

    let responder = cluster.responder(1, "warehouse", 64)?;
    responder.until_ready(GRACE).await?;
    cluster.until_tally_at_least(1, WAKES_REQUESTED, 1).await?;
    cluster.until_wakes_served(1).await?;
    let seen = std::cell::Cell::new(0);
    let completed = until("a thousand calls completed", GRACE * 6, || async {
        let count = listed(&cluster, "COMPLETED").await.ok()?;
        seen.set(count);
        (count == ONE_WAKE).then_some(())
    })
    .await;
    if completed.is_err() {
        let mut states = Vec::new();
        for state in ["WAITING", "QUEUED", "RUNNING", "COMPLETED"] {
            states.push((state, listed(&cluster, state).await?));
        }
        return Err(format!("a thousand calls did not complete: {states:?}").into());
    }

    let still_waiting = listed(&cluster, "WAITING").await?;
    assert_eq!(still_waiting, 1, "the wake read more than its ten pages");

    moving_until_the_wait_reaper_passed_twice(
        &cluster,
        2,
        RECHECK + std::time::Duration::from_mins(1),
    )
    .await?;
    cluster.move_clock(RECHECK).await?;
    until("the last call completed", GRACE * 2, || async {
        (listed(&cluster, "COMPLETED").await.ok()? == WAITING).then_some(())
    })
    .await?;
    assert_eq!(listed(&cluster, "WAITING").await?, 0);
    Ok(())
}
