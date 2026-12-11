//! A responder whose token endpoint is cut: the Session it holds expires, and a node that ends a renewed one
//! twice ends the responder.

use ostrel_core::armed_waits::SESSION_CLAIM_LABEL;
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::frame_relay::{Direction, FrameRelay, Rpc};
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, until};
use ostrel_e2e::warehouse::invoice_number;

use crate::support::{LONG_CALL, Test, cluster_with, invoice_of, issue_call};
use crate::tokens::{PAST_THE_EXPIRY, short_lived_tokens_on_a_manual_clock};

/// More renewals than a responder writes in the time its tokens live.
const RENEWALS_SWALLOWED: usize = 20;
/// The node the responders of these scenarios connect to.
const NODE: usize = 1;
const HELLOS_OF_THE_FIRST_SESSION_AND_THE_ONE_AFTER_THE_CUT: usize = 2;

async fn until_the_first_session_is_confirmed(relay: &FrameRelay) -> Test {
    relay
        .until_count(
            "the responder writing what it writes once the node confirmed its Session",
            Rpc::Session,
            Direction::ToNode,
            "Grant",
            1,
            GRACE,
        )
        .await?;
    Ok(())
}

async fn until_session_ended_unauthenticated(cluster: &Cluster, node: usize) -> Test {
    until(
        "the node ending a Session unauthenticated",
        GRACE,
        || async {
            cluster
                .node(node)
                .logs
                .lines()
                .iter()
                .any(|line| line.contains("a session is no longer authenticated"))
                .then_some(())
        },
    )
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_whose_token_endpoint_is_cut_loses_its_session_at_the_expiry_and_serves_again_through_a_new_one_once_the_endpoint_is_back()
-> Test {
    let cluster = cluster_with(short_lived_tokens_on_a_manual_clock(2)?).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(1)]).await?;
    let tokens = Proxy::start(vec![cluster.data_address(1)]).await?;
    let responder = cluster.responder_via(&relay.endpoint(), &tokens.endpoint(), "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    responder
        .event("the first probe served", "finished probe", GRACE)
        .await?;
    let probes_before_the_cut = responder.settled_count("finished probe").await?;

    tokens.point_at(Vec::new());
    tokens.cut_connections();
    until_the_first_session_is_confirmed(&relay).await?;
    cluster.advance_clock(PAST_THE_EXPIRY).await?;
    until_session_ended_unauthenticated(&cluster, 1).await?;
    tokens.point_at(vec![cluster.data_address(1)]);
    relay
        .until_count(
            "a Session opened with a token granted again",
            Rpc::Session,
            Direction::ToNode,
            "Hello",
            HELLOS_OF_THE_FIRST_SESSION_AND_THE_ONE_AFTER_THE_CUT,
            GRACE,
        )
        .await?;
    cluster.until_serving(&caller).await?;
    responder
        .until_count("finished probe", probes_before_the_cut + 1, GRACE)
        .await?;
    let served = caller.call(issue_call("after-the-cut", LONG_CALL)?).await;

    assert_eq!(
        relay.count(Rpc::Session, Direction::ToNode, "Hello")?,
        HELLOS_OF_THE_FIRST_SESSION_AND_THE_ONE_AFTER_THE_CUT,
        "no Session opened between the cut and the restored endpoint: a Hello sent while cut would come before the one after the restore, and be counted by now"
    );
    assert_eq!(invoice_of(served)?, invoice_number("after-the-cut"));
    responder.exactly("started after-the-cut", 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_that_ends_a_renewed_session_unauthenticated_a_second_time_ends_the_responder_with_the_refusal_it_gave()
-> Test {
    let cluster = cluster_with(short_lived_tokens_on_a_manual_clock(2)?).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(1)]).await?;
    let mut responder = cluster.responder_through(&relay.endpoint(), 1, "warehouse", 2)?;
    responder.until_ready(GRACE).await?;

    for _renewal in 0..RENEWALS_SWALLOWED {
        relay.swallow_next(Rpc::Session, Direction::ToNode, "Reauth")?;
    }
    until_the_first_session_is_confirmed(&relay).await?;
    let first_session = cluster
        .until_every_instance_asleep(NODE, SESSION_CLAIM_LABEL)
        .await?;
    cluster.advance_clock(PAST_THE_EXPIRY).await?;
    relay
        .until_count(
            "a Session opened with a renewed token",
            Rpc::Session,
            Direction::ToNode,
            "Hello",
            2,
            GRACE,
        )
        .await?;
    relay
        .until_count(
            "the responder writing what it writes on the renewed Session once the node confirmed it",
            Rpc::Session,
            Direction::ToNode,
            "Grant",
            2,
            GRACE,
        )
        .await?;
    cluster
        .until_a_new_instance_asleep(NODE, SESSION_CLAIM_LABEL, &first_session)
        .await?;
    cluster.advance_clock(PAST_THE_EXPIRY).await?;
    let exit = responder.exited_within(GRACE).await?;

    assert_eq!(exit.code(), Some(1));
    assert_eq!(
        relay.count(Rpc::Session, Direction::ToNode, "Hello")?,
        2,
        "the first Session ended, and the one opened with a renewed token ended too"
    );
    assert_eq!(
        responder.events.lines().last().map(String::as_str),
        Some(
            "the node refused the session Unauthenticated: the session is no longer authenticated"
        )
    );
    Ok(())
}
