//! `/readyz` on the manual clock of the nodes: the freshness of the Backend's answer is judged on the clock the
//! probe that stamps it waits on, so a move of the clock past the window does not leave a node unready once the
//! probe has run.

use std::time::Duration;

use ostrel::node::readiness::BACKEND_FRESHNESS;
use ostrel_core::armed_waits::BACKEND_PROBE_LABEL;
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::Extra;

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
