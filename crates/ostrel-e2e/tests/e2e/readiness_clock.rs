//! `/readyz` on the manual clock of the nodes: the freshness of the Backend's answer is judged on the clock the
//! probe that stamps it waits on, so a move of the clock past the window does not leave a node unready once the
//! probe has run, and stays unready while the probe cannot be answered.

use std::time::Duration;

use ostrel::node::readiness::BACKEND_FRESHNESS;
use ostrel_core::armed_waits::BACKEND_PROBE_LABEL;
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::wait::{GRACE, until};

use crate::support::{Test, cluster_with, options};

const A_MICROSECOND: Duration = Duration::from_micros(1);

#[tokio::test(flavor = "multi_thread")]
async fn a_node_is_ready_after_the_clock_moved_past_the_freshness_window_once_its_probe_has_run_again()
-> Test {
    let mut options = options(1);
    options.extra = Extra {
        options: ConfigOptions {
            manual_clock: true,
            ..ConfigOptions::default()
        },
        ..Extra::default()
    };
    let cluster = cluster_with(options).await?;
    let before = cluster.until_asleep(0, BACKEND_PROBE_LABEL).await?;
    let ready_before = cluster.node(0).ready_status().await;

    cluster
        .advance_clock_past_a_node_lease(BACKEND_FRESHNESS + A_MICROSECOND)
        .await?;
    cluster
        .until_asleep_after(0, BACKEND_PROBE_LABEL, before)
        .await?;
    let ready_after = cluster.node(0).ready_status().await;

    assert_eq!(ready_before, Ok(Some(200)));
    assert_eq!(ready_after, Ok(Some(200)));
    Ok(())
}

/// The Backend's answer is held at a relay the scenario owns, so that the probe the move wakes is in flight and
/// cannot stamp: the node is unready because the clock passed the window, which is the only thing that can turn
/// it unready here, and ready again once the answer arrives.
#[tokio::test(flavor = "multi_thread")]
async fn a_node_whose_backend_cannot_answer_its_probe_is_unready_once_the_clock_passed_the_window_and_ready_when_the_answer_arrives()
-> Test {
    let mut options = options(1);
    options.extra = Extra {
        options: ConfigOptions {
            manual_clock: true,
            ..ConfigOptions::default()
        },
        redis_relay: true,
        ..Extra::default()
    };
    let cluster = cluster_with(options).await?;
    let relay = cluster
        .node(0)
        .backend_relay()
        .ok_or("the node reaches Redis through no relay")?;
    cluster.until_asleep(0, BACKEND_PROBE_LABEL).await?;
    relay.hold().await;
    let held_before_the_move = cluster.node(0).ready_status().await;

    let reached = cluster
        .move_clock(BACKEND_FRESHNESS + A_MICROSECOND)
        .await?;
    let unready = until("the node reading unready", GRACE, || async {
        (cluster.node(0).ready_status().await == Ok(Some(503))).then_some(())
    })
    .await;
    relay.release();
    let ready_again = until("the node reading ready again", GRACE, || async {
        (cluster.node(0).ready_status().await == Ok(Some(200))).then_some(())
    })
    .await;
    cluster.until_every_node_read_clock(reached).await?;

    assert_eq!(
        held_before_the_move,
        Ok(Some(200)),
        "a held Backend with a clock that stands still is ready"
    );
    unready?;
    ready_again?;
    Ok(())
}
