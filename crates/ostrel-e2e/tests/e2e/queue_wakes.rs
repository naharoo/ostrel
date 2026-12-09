//! A call queued for a responder that is idle with credits reaches it at once, and not when its Session next
//! polls for claims.

use std::time::Duration;

use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::node_config::Timing;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::invoice_number;
use ostrel_testkit::billing_contract::Invoices;

use crate::support::{LONG_CALL, Test, accepted, cluster_with, invoice_of, issue_call, options};

/// Far beyond what any scenario waits, so a call that ends in time was claimed on a notification.
const POLL_FAR_AWAY: Duration = Duration::from_mins(10);

#[tokio::test(flavor = "multi_thread")]
async fn a_call_queued_for_an_idle_responder_on_another_node_reaches_it_without_waiting_for_the_poll()
-> Test {
    let cluster = cluster_with(ClusterOptions {
        timing: Timing {
            poll_interval: POLL_FAR_AWAY,
            ..Timing::default()
        },
        ..options(3)
    })
    .await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_credits_advertised(Invoices::ISSUE, 1).await?;

    let handle = accepted(&caller, issue_call("o-queued", LONG_CALL)?).await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert_eq!(invoice_of(completion)?, invoice_number("o-queued"));
    responder.exactly("started o-queued", 1).await?;
    Ok(())
}
