//! A responder whose token endpoint is cut: the Session it holds expires, and a node that ends it twice ends
//! the responder.

use std::time::Duration;

use ostrel_e2e::frame_relay::{Direction, FrameRelay, Rpc};
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, until};
use ostrel_e2e::warehouse::invoice_number;

use crate::support::{LONG_CALL, Test, cluster_with, invoice_of, issue_call};
use crate::tokens::short_lived_tokens;

const TOKEN_LIFETIME: Duration = Duration::from_secs(6);

#[tokio::test(flavor = "multi_thread")]
async fn a_responder_whose_token_endpoint_is_cut_loses_its_session_at_the_expiry_and_serves_again_through_a_new_one_once_the_endpoint_is_back()
-> Test {
    let cluster = cluster_with(short_lived_tokens(2)?).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(1)]).await?;
    let tokens = Proxy::start(vec![cluster.data_address(1)]).await?;
    let responder = cluster.responder_via(&relay.endpoint(), &tokens.endpoint(), "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;

    tokens.point_at(Vec::new());
    tokens.cut_connections();
    let reopened = relay
        .until_count(
            "the Session the node ended being opened again",
            Rpc::Session,
            Direction::ToNode,
            "Hello",
            2,
            TOKEN_LIFETIME * 3,
        )
        .await;
    tokens.point_at(vec![cluster.data_address(1)]);
    let reopened_after_restore = relay
        .until_count(
            "a Session opened with a token the endpoint granted again",
            Rpc::Session,
            Direction::ToNode,
            "Hello",
            2,
            GRACE,
        )
        .await?;
    cluster.until_serving(&caller).await?;
    let served = caller.call(issue_call("after-the-cut", LONG_CALL)?).await;

    assert!(reopened.is_err(), "a Session cannot open without a token");
    assert!(reopened_after_restore >= 2);
    assert_eq!(invoice_of(served)?, invoice_number("after-the-cut"));
    assert_eq!(responder.count("started after-the-cut"), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_that_ends_a_renewed_session_unauthenticated_a_second_time_ends_the_responder_with_the_refusal_it_gave()
-> Test {
    let cluster = cluster_with(short_lived_tokens(2)?).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(1)]).await?;
    let tokens = Proxy::start(vec![cluster.data_address(1)]).await?;
    let mut responder =
        cluster.responder_via(&relay.endpoint(), &tokens.endpoint(), "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;

    tokens.point_at(Vec::new());
    tokens.cut_connections();
    until("the first Session expiring", TOKEN_LIFETIME * 2, || async {
        None::<()>.or_else(|| {
            (relay.count(Rpc::Session, Direction::ToNode, "Hello").ok()? >= 1).then_some(())
        })
    })
    .await?;
    tokens.point_at(vec![cluster.data_address(1)]);
    cluster.until_serving(&caller).await?;
    tokens.point_at(Vec::new());
    tokens.cut_connections();
    let exit = responder.exited_within(TOKEN_LIFETIME * 3 + GRACE).await?;

    assert_eq!(exit.code(), Some(1));
    assert_eq!(
        responder.events.lines().last().map(String::as_str),
        Some(
            "the gateway refused the responder: UNAUTHENTICATED: the session is no longer authenticated"
        )
    );
    Ok(())
}
