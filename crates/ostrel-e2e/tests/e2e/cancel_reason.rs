//! What a handler is told of a cancel it did not ask for: the reason the caller gave.

use ostrel_e2e::wait::GRACE;
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::CancelReason;

use crate::support::{LONG_CALL, Test, accepted, cluster_serving_contracts, issue_call};

#[tokio::test(flavor = "multi_thread")]
async fn the_reason_a_caller_gives_for_a_cancel_reaches_the_handler_of_the_attempt() -> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let mut responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::AfterCancelled("answer".to_owned()).order_id("reason");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    handle
        .cancel(CancelReason::try_from("no longer needed".to_owned())?)
        .await?;

    let heartbeat = cluster.timing().heartbeat_interval;
    responder
        .event(
            "the handler told why it is stopped",
            &format!("stopped {order}: the call was cancelled: no longer needed"),
            heartbeat + GRACE,
        )
        .await?;
    responder.release("answer").await?;
    Ok(())
}
