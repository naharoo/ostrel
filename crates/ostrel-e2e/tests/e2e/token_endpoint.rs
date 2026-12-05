//! A responder whose token endpoint is cut: the Session it holds expires, and a node that ends a renewed one
//! twice ends the responder.

use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::frame_relay::{Direction, FrameRelay, Rpc};
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, until};
use ostrel_e2e::warehouse::invoice_number;

use crate::support::{LONG_CALL, Test, cluster_with, invoice_of, issue_call};
use crate::tokens::{TOKEN_LIFETIME, short_lived_tokens};

/// More renewals than a responder writes in the time its tokens live.
const RENEWALS_SWALLOWED: usize = 20;

async fn until_session_ended_unauthenticated(cluster: &Cluster, node: usize) -> Test {
    until(
        "the node ending a Session unauthenticated",
        TOKEN_LIFETIME * 2 + GRACE,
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
    let cluster = cluster_with(short_lived_tokens(2)?).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(1)]).await?;
    let tokens = Proxy::start(vec![cluster.data_address(1)]).await?;
    let responder = cluster.responder_via(&relay.endpoint(), &tokens.endpoint(), "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    responder
        .event("the first probe served", "finished probe", GRACE)
        .await?;
    let probes_before_the_cut = responder.count("finished probe");

    tokens.point_at(Vec::new());
    tokens.cut_connections();
    until_session_ended_unauthenticated(&cluster, 1).await?;
    let hellos_while_cut = relay.count(Rpc::Session, Direction::ToNode, "Hello")?;
    tokens.point_at(vec![cluster.data_address(1)]);
    relay
        .until_count(
            "a Session opened with a token granted again",
            Rpc::Session,
            Direction::ToNode,
            "Hello",
            hellos_while_cut + 1,
            GRACE,
        )
        .await?;
    cluster.until_serving(&caller).await?;
    until("a probe served by the new Session", GRACE, || async {
        (responder.count("finished probe") > probes_before_the_cut).then_some(())
    })
    .await?;
    let served = caller.call(issue_call("after-the-cut", LONG_CALL)?).await;

    assert_eq!(hellos_while_cut, 1, "no Session opens without a token");
    assert_eq!(invoice_of(served)?, invoice_number("after-the-cut"));
    assert_eq!(responder.count("started after-the-cut"), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_that_ends_a_renewed_session_unauthenticated_a_second_time_ends_the_responder_with_the_refusal_it_gave()
-> Test {
    let cluster = cluster_with(short_lived_tokens(2)?).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(1)]).await?;
    let mut responder = cluster.responder_through(&relay.endpoint(), 1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;

    for _renewal in 0..RENEWALS_SWALLOWED {
        relay.swallow_next(Rpc::Session, Direction::ToNode, "Reauth")?;
    }
    let exit = responder.exited_within(TOKEN_LIFETIME * 4 + GRACE).await?;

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
