//! A cluster whose nodes and Backend read a clock the scenario moves.

use std::time::Duration;

use ostrel_e2e::cluster::{ClusterError, ClusterOptions};
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::{Executed, OutcomeCode};

use crate::support::{
    Test, accepted, cluster_serving_contracts, cluster_with, failed, issue_call, options,
};

const LONG_DEADLINE: Duration = Duration::from_mins(20);

fn manual_clock(nodes: usize) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        timing: Timing {
            lease_ttl: Duration::from_hours(3),
            ..Timing::default()
        },
        ..options(nodes)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_with_a_long_deadline_ends_deadline_exceeded_once_the_clock_is_advanced_and_not_before()
-> Test {
    let cluster = cluster_with(manual_clock(3)).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Hang.order_id("slow");
    let handle = accepted(&caller, issue_call(&order, LONG_DEADLINE)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    let ending = handle.result();
    tokio::pin!(ending);
    let early = bounded("the call not ending", Duration::from_secs(3), &mut ending).await;
    cluster.advance_clock(LONG_DEADLINE + Duration::from_secs(1))?;
    let completion = bounded("the call ending", GRACE, ending).await?;

    assert!(
        early.is_err(),
        "the call ended before the clock moved: {early:?}"
    );
    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::DeadlineExceeded, Executed::Unknown, "")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cluster_that_did_not_ask_for_a_manual_clock_refuses_to_advance_one() -> Test {
    let cluster = cluster_serving_contracts(1).await?;

    let advanced = cluster.advance_clock(Duration::from_secs(60));

    assert!(
        matches!(advanced, Err(ClusterError::NoManualClock)),
        "{advanced:?}"
    );
    Ok(())
}
