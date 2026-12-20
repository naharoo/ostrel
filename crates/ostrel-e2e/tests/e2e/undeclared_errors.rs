//! A handler that ends with `HandlerError::undeclared`, through `?` on the error of its own work:
//! what the caller is told of it, what the cluster records, and that the responder serves on.

use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_gateway_proto::ostrel::gateway::v1::{
    Executed as WireExecuted, OutcomeCode as WireCode,
};
use ostrel_sdk::{Executed, OutcomeCode};

use crate::support::{
    LONG_CALL, Test, accepted, cluster_serving_contracts, failed, invoice_of, issue_call,
    outcome_of, recorded, triple,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_handler_that_ends_with_an_undeclared_error_ends_responder_failed_without_the_error_and_keeps_serving()
-> Test {
    let cluster = cluster_serving_contracts(3).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    let order = Behaviour::FailsUndeclared.order_id("storage-marker-no-caller-may-read");
    let handle = accepted(&caller, issue_call(&order, LONG_CALL)?).await?;
    let call_id = handle.call_id();

    let completion = bounded("the call ending", GRACE, handle.result()).await?;
    let status = recorded(&cluster, 2, call_id).await?;

    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;
    let failure = failed(completion)?;
    assert_eq!(
        (failure.code(), failure.executed(), failure.detail_code()),
        (
            OutcomeCode::ResponderFailed,
            Executed::Unknown,
            "UNDECLARED_ERROR"
        )
    );
    let outcome = outcome_of(&status)?;
    assert_eq!(
        triple(outcome),
        (
            WireCode::ResponderFailed,
            WireExecuted::Unknown,
            "UNDECLARED_ERROR"
        )
    );
    assert!(
        !failure.detail().contains("storage-marker") && !outcome.detail.contains("storage-marker"),
        "the error of the handler reached a caller: {} / {}",
        failure.detail(),
        outcome.detail
    );
    let next = Behaviour::Answer.order_id("after-undeclared");
    let served = accepted(&caller, issue_call(&next, LONG_CALL)?).await?;
    assert_eq!(
        invoice_of(bounded("the next call ending", GRACE, served.result()).await?)?,
        invoice_number(&next)
    );
    Ok(())
}
