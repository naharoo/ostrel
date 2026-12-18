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
async fn a_node_with_a_ready_grace_is_not_ready_at_once_accepts_at_one_second_and_refuses_at_three()
-> Test {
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
    let held = bounded(
        "a connection one second into the grace",
        GRACE,
        TcpStream::connect(data),
    )
    .await?;
    held?;

    cluster.advance_clock(THEN_TO_THREE_SECONDS).await?;
    until(
        "the connection three seconds in being refused",
        GRACE,
        || async { TcpStream::connect(data).await.err().map(|_refused| ()) },
    )
    .await?;
    let drain_timeout = cluster.timing().drain_timeout;
    let exit = cluster.nodes[0]
        .exited_within(drain_timeout + GRACE)
        .await?;
    assert_eq!(exit.code(), Some(0));
    Ok(())
}

const BEYOND_ANY_REAL_WAIT: Duration = Duration::from_hours(1);
/// A second before the hour is over, and the two seconds that take the clock a second past it.
const A_SECOND_BEFORE_THE_HOUR: Duration = Duration::from_secs(3599);
const THEN_TWO_SECONDS: Duration = Duration::from_secs(2);

/// A grace that no real wait of the scenario reaches ends only when the node's clock says so. The mutation that
/// fails it: the grace is waited on real time, so the connection past the hour is still accepted.
#[tokio::test(flavor = "multi_thread")]
async fn a_ready_grace_of_an_hour_is_over_when_the_node_clock_passes_the_hour_and_not_before()
-> Test {
    let mut options = on_a_manual_clock(1);
    options.timing.ready_grace = BEYOND_ANY_REAL_WAIT;
    let cluster = cluster_with(options).await?;
    let data = cluster.data_address(0);

    cluster.nodes[0].terminate()?;
    cluster.until_asleep(0, READY_GRACE_LABEL).await?;
    cluster.advance_clock(A_SECOND_BEFORE_THE_HOUR).await?;
    let held = bounded(
        "a connection a second before the hour is over",
        GRACE,
        TcpStream::connect(data),
    )
    .await?;
    held?;

    cluster.advance_clock(THEN_TWO_SECONDS).await?;
    until(
        "the connection a second past the hour being refused",
        GRACE,
        || async { TcpStream::connect(data).await.err().map(|_refused| ()) },
    )
    .await?;
    Ok(())
}

/// How long the node stays in its grace in [`a_draining_node_is_listed_as_draining_by_the_nodes_route`]: longer
/// than any move the scenario makes.
const A_LONG_GRACE: Duration = Duration::from_hours(1);

/// What the node's lease heartbeat waits between renewals.
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);

/// The mutation that fails it: the heartbeat does not publish the flag, and the list shows the node as it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_draining_node_is_listed_as_draining_by_the_nodes_route_and_the_other_node_is_not() -> Test
{
    let mut options = on_a_manual_clock(2);
    options.timing.ready_grace = A_LONG_GRACE;
    let cluster = cluster_with(options).await?;
    let id_of =
        |text: String| ostrel_e2e::node_records::node_id_of(&text).ok_or("a scrape names no node");
    let draining_id = id_of(cluster.nodes[1].metrics().await?)?;
    let steady_id = id_of(cluster.nodes[0].metrics().await?)?;

    cluster.nodes[1].terminate()?;
    cluster.until_asleep(1, READY_GRACE_LABEL).await?;
    cluster
        .until_asleep(1, ostrel_core::armed_waits::NODE_LEASE_HEARTBEAT_LABEL)
        .await?;
    cluster.advance_clock(HEARTBEAT_INTERVAL).await?;

    let listed = until("the draining node listed as draining", GRACE, || async {
        let nodes = cluster.admin_get(0, "/nodes").await.ok()?;
        let draining_of = |id: &str| {
            nodes.body["items"]
                .as_array()?
                .iter()
                .find(|node| node["nodeId"] == id)
                .map(|node| node["draining"].clone())
        };
        (draining_of(&draining_id)? == true).then(|| draining_of(&steady_id))
    })
    .await?;

    assert_eq!(listed, Some(serde_json::Value::Bool(false)));
    Ok(())
}

/// The seconds the hook of the example asks for, asked of a real node on its real clock: the answer comes after
/// them, a 200 whole, though the node holds the ops connection that long.
#[tokio::test(flavor = "multi_thread")]
async fn the_ops_port_answers_a_prestop_request_after_the_seconds_it_asked_for_and_not_before()
-> Test {
    const ASKED: Duration = Duration::from_secs(2);
    let cluster = cluster_with(crate::support::options(1)).await?;
    let url = format!(
        "{}/prestop?seconds={}",
        cluster.node(0).ops_url(),
        ASKED.as_secs()
    );
    let asked_at = std::time::Instant::now();

    let answered = bounded(
        "the prestop answer",
        ASKED + GRACE,
        crate::http_support::Request::get(&url).send(),
    )
    .await??;

    assert_eq!(
        (answered.status, answered.body.as_slice()),
        (200, b"ok".as_slice())
    );
    assert!(
        asked_at.elapsed() >= ASKED,
        "answered after {:?}, before the {ASKED:?} it was asked to wait",
        asked_at.elapsed()
    );
    let refused = crate::http_support::Request::get(&format!(
        "{}/prestop?seconds=61",
        cluster.node(0).ops_url()
    ))
    .send()
    .await?;
    assert_eq!(refused.status, 400);
    Ok(())
}
