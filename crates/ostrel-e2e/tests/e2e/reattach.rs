//! What the SDK does when the connection of a call to its node breaks: before the node said it accepted the
//! call, and after.

use ostrel_e2e::frame_relay::{Direction, FrameRelay, Rpc};
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_sdk::{Executed, Interruption, OutcomeCode};

use crate::support::{
    LONG_CALL, Test, accepted, cluster_serving_contracts, invoice_of, issue_call, written,
};

#[tokio::test(flavor = "multi_thread")]
async fn when_the_sdk_loses_its_connection_to_a_node_it_attaches_once_and_still_gets_the_result()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(0)]).await?;
    let cutter = Proxy::start(vec![relay.address()]).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let direct = cluster.client(2).await?;
    cluster.until_serving(&direct).await?;
    let caller = cluster.client_through(&cutter.endpoint(), 0).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("reattach");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    assert_eq!(relay.count(Rpc::Attach, Direction::ToNode, "Header")?, 0);

    let waiting = tokio::spawn(handle.result());
    cutter.cut_connections();
    relay
        .until_count(
            "the attach after the cut",
            Rpc::Attach,
            Direction::ToNode,
            "Header",
            1,
            GRACE,
        )
        .await?;
    responder.release("held").await?;
    let completion = bounded("the result", GRACE, waiting).await??;

    assert_eq!(invoice_of(completion)?, invoice_number(&order));
    assert_eq!(relay.count(Rpc::Invoke, Direction::ToNode, "Header")?, 1);
    assert_eq!(relay.count(Rpc::Attach, Direction::ToNode, "Header")?, 1);
    assert_eq!(responder.count(&format!("started {order}")), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_whose_connection_broke_before_accepted_is_never_submitted_again_and_the_caller_is_told_it_may_have_run()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(0)]).await?;
    let cutter = Proxy::start(vec![relay.address()]).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let direct = cluster.client(2).await?;
    cluster.until_serving(&direct).await?;
    let caller = cluster.client_through(&cutter.endpoint(), 0).await?;
    relay.swallow_next(Rpc::Invoke, Direction::ToClient, "Accepted")?;
    // Held, so that the call cannot end before the cut: an answer that reached the caller before its
    // `Accepted` would be a protocol violation, not a broken connection.
    let order = Behaviour::Gate("held".to_owned()).order_id("unaccepted");
    let admitted_before = written(&cluster).await?.admitted;

    let (started, cut) = tokio::join!(caller.start(issue_call(&order, LONG_CALL)?), async {
        relay
            .until_count(
                "the accepted the caller never gets",
                Rpc::Invoke,
                Direction::ToClient,
                "Accepted",
                1,
                GRACE,
            )
            .await?;
        cutter.cut_connections();
        Ok::<(), ostrel_e2e::wait::Stalled>(())
    });
    cut?;

    let failure = started
        .err()
        .ok_or("the call that was never accepted started")?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (OutcomeCode::Unavailable, Executed::Unknown, ""),
        "{failure:?}"
    );
    assert!(
        matches!(
            failure.interruption(),
            Some(Interruption::BeforeAccepted { .. })
        ),
        "{failure:?}"
    );
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    until("the call admitted once", GRACE, || async {
        ((written(&cluster).await.ok()?.admitted - admitted_before - 1.0).abs() < 0.5).then_some(())
    })
    .await?;
    assert_eq!(relay.count(Rpc::Invoke, Direction::ToNode, "Header")?, 1);
    assert_eq!(relay.count(Rpc::Attach, Direction::ToNode, "Header")?, 0);
    assert_eq!(responder.count(&format!("started {order}")), 1);
    Ok(())
}
