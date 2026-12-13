//! A link that stays open and carries nothing: the node stops answering, the connection does not close. What
//! ends the wait is the SDK's own timer, which the scenario orders its move of the clock on.
//!
//! The link is held, not swallowed: a held chunk waits in order and is delivered when the scenario releases it,
//! so the HTTP/2 framing of the connection stays whole and what the SDK does next is the SDK's own doing.

use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::frame_relay::{Direction, FrameRelay, Rpc};
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_sdk::backoff::ReconnectBackoff;
use ostrel_sdk::time::waits;
use std::time::Duration;

use crate::support::{
    LEASE_TTL, LONG_CALL, Test, accepted, cluster_with, invoice_of, issue_call, on_a_manual_clock,
    with_tokens_out_of_reach_of_the_clock,
};

/// The longest the SDK's reconnect and re-attach wait before the first try again: the first window of its
/// backoff, whatever the draw below it.
const FIRST_BACKOFF_WINDOW: Duration = ReconnectBackoff::FIRST_WINDOW;

fn manual_clock_cluster() -> ostrel_e2e::cluster::ClusterOptions {
    with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(1))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_whose_link_goes_silent_re_attaches_when_the_clock_passes_its_keepalive_silence()
-> Test {
    let cluster = cluster_with(manual_clock_cluster()).await?;
    let mut responder = cluster.responder(0, "warehouse", 2)?;
    responder.until_ready(GRACE).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(0)]).await?;
    let link = Proxy::start(vec![relay.address()]).await?;
    let caller = cluster
        .client_through_on_the_manual_clock(&link.endpoint(), 0)
        .await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("half-open-caller");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let waiting = tokio::spawn(async move { handle.result().await });
    cluster
        .until_sdk_asleep(waits::KEEPALIVE_SILENCE, 1)
        .await?;
    assert_eq!(relay.count(Rpc::Attach, Direction::ToNode, "Header")?, 0);
    assert_eq!(Cluster::sdk_wait(waits::KEEPALIVE_SILENCE).ended, 0);
    assert_eq!(Cluster::sdk_wait(waits::REATTACH_BACKOFF).started, 0);

    link.hold().await;
    cluster
        .advance_clock(cluster.keepalive_interval() * 3)
        .await?;
    let backoff = cluster
        .until_sdk_wait_settled(waits::REATTACH_BACKOFF)
        .await?;
    assert_eq!(
        Cluster::sdk_wait(waits::KEEPALIVE_SILENCE).ended,
        1,
        "the stream was ended by the silence timer running out, and by nothing else"
    );
    link.release();
    if backoff.asleep > 0 {
        cluster.advance_clock(FIRST_BACKOFF_WINDOW).await?;
    }
    relay
        .until_count(
            "the re-attach of the caller",
            Rpc::Attach,
            Direction::ToNode,
            "Header",
            1,
            GRACE,
        )
        .await?;
    responder.release("held").await?;
    let completion = bounded("the call ending", GRACE, waiting).await??;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    assert_eq!(
        relay.count(Rpc::Invoke, Direction::ToNode, "Header")?,
        1,
        "the call was submitted once"
    );
    assert_eq!(
        relay.count(Rpc::Attach, Direction::ToNode, "Header")?,
        1,
        "the silence of the stream was answered by one re-attach"
    );
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_whose_link_goes_silent_ends_its_session_when_the_clock_passes_the_lease_and_opens_another()
-> Test {
    let cluster = cluster_with(manual_clock_cluster()).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(0)]).await?;
    let link = Proxy::start(vec![relay.address()]).await?;
    let responder = cluster.responder_on_the_manual_clock_via(
        &link.endpoint(),
        &cluster.node(0).data_endpoint(),
        "warehouse",
        2,
    )?;
    responder.until_ready(GRACE).await?;
    cluster
        .until_responder_asleep(&responder, waits::SESSION_HEARTBEAT, 1)
        .await?;
    assert_eq!(relay.count(Rpc::Session, Direction::ToNode, "Hello")?, 1);
    assert_eq!(
        cluster
            .responder_wait(&responder, waits::SESSION_HEARTBEAT)
            .await?
            .ended,
        0
    );
    assert_eq!(
        cluster
            .responder_wait(&responder, waits::RECONNECT_BACKOFF)
            .await?
            .started,
        0
    );

    link.hold().await;
    cluster.advance_clock(LEASE_TTL).await?;
    let backoff = cluster
        .until_responder_wait_settled(&responder, waits::RECONNECT_BACKOFF)
        .await?;
    assert_eq!(
        cluster
            .responder_wait(&responder, waits::SESSION_HEARTBEAT)
            .await?
            .ended,
        1,
        "the Session was ended by the heartbeat that read the silence against the lease, once"
    );
    link.release();
    if backoff.asleep > 0 {
        cluster.advance_clock(FIRST_BACKOFF_WINDOW).await?;
    }
    relay
        .until_count(
            "the responder opening another Session",
            Rpc::Session,
            Direction::ToNode,
            "Hello",
            2,
            GRACE,
        )
        .await?;
    relay
        .until_count(
            "the responder registering in it",
            Rpc::Session,
            Direction::ToNode,
            "Register",
            2,
            GRACE,
        )
        .await?;

    assert_eq!(relay.count(Rpc::Session, Direction::ToNode, "Hello")?, 2);
    Ok(())
}
