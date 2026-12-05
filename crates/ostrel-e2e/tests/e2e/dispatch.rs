//! A call is dispatched by the node that admitted it, at once, and not when the watchdog of a node that died
//! would have dispatched it.

use std::time::Duration;

use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::node_config::Timing;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::invoice_number;
use ostrel_sdk::{Executed, OutcomeCode};

use crate::support::{
    LONG_CALL, Test, accepted, cluster_with, failed, invoice_of, issue_call, options,
};

/// Far beyond what any scenario waits, so a call that ends in time was dispatched by the node that admitted it.
const WATCHDOG_GRACE: Duration = Duration::from_mins(10);

fn watchdog_far_away(nodes: usize) -> ClusterOptions {
    ClusterOptions {
        timing: Timing {
            dispatch_grace: WATCHDOG_GRACE,
            ..Timing::default()
        },
        ..options(nodes)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_reaches_its_responder_without_waiting_for_the_dispatch_grace() -> Test {
    let cluster = cluster_with(watchdog_far_away(3)).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;

    let handle = accepted(&caller, issue_call("o-at-once", LONG_CALL)?).await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number("o-at-once"));
    assert_eq!(responder.count("started o-at-once"), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_nobody_serves_ends_no_responders_without_waiting_for_the_dispatch_grace() -> Test {
    let cluster = cluster_with(watchdog_far_away(2)).await?;
    let caller = cluster.client(0).await?;

    let handle = accepted(&caller, issue_call("o-nobody", LONG_CALL)?).await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::NoResponders, Executed::No, "")
    );
    Ok(())
}
