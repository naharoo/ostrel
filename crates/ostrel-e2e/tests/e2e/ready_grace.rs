//! A node with `node.ready_grace` marks itself not ready at once, goes on accepting connections until the
//! grace has passed on its clock, and then stops accepting.

use std::time::Duration;

use ostrel_core::armed_waits::READY_GRACE_LABEL;
use ostrel_e2e::wait::{GRACE, bounded, until};
use tokio::net::TcpStream;

use crate::support::{Test, cluster_with, not_ready, on_a_manual_clock};

const READY_GRACE: Duration = Duration::from_secs(2);
const ONE_SECOND_IN: Duration = Duration::from_secs(1);
/// What the second move adds, which makes it three seconds in all.
const THEN_TO_THREE_SECONDS: Duration = Duration::from_secs(2);

/// The mutations that fail it: no grace at all (the connection at one second is refused), and a grace that
/// does not end (the connection at three seconds is accepted, and the node never exits).
#[tokio::test(flavor = "multi_thread")]
async fn a_node_with_a_ready_grace_is_not_ready_at_once_accepts_at_one_second_and_refuses_at_three() -> Test
{
    let mut options = on_a_manual_clock(1);
    options.timing.ready_grace = READY_GRACE;
    let mut cluster = cluster_with(options).await?;
    let data = cluster.data_address(0);

    cluster.nodes[0].terminate()?;
    cluster.until_asleep(0, READY_GRACE_LABEL).await?;
    until("the draining node refusing readiness", GRACE, || async {
        not_ready(cluster.nodes[0].ready_status().await)
    })
    .await?;
    cluster.advance_clock(ONE_SECOND_IN).await?;
    let held = bounded("a connection one second into the grace", GRACE, TcpStream::connect(data)).await?;
    held?;

    cluster.advance_clock(THEN_TO_THREE_SECONDS).await?;
    until("the connection three seconds in being refused", GRACE, || async {
        TcpStream::connect(data).await.err().map(|_refused| ())
    })
    .await?;
    let drain_timeout = cluster.timing().drain_timeout;
    let exit = cluster.nodes[0].exited_within(drain_timeout + GRACE).await?;
    assert_eq!(exit.code(), Some(0));
    Ok(())
}
