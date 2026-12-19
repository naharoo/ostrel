//! A call started as its connection breaks, through a real node: the connection a caller dialed is cut after the
//! dial and before the first request is written on it, the caller's runtime hands the request back unwritten
//! and sends it again on a fresh connection, and the node admits and runs the call once.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};
use ostrel_sdk::Call;
use ostrel_sdk::test_hooks::AfterDial;

use crate::dedup::{create_call_within, order_of};
use crate::quotas::written_with_every_call_counted;
use crate::support::{LONG_CALL, Test, cluster_serving_contracts, invoice_of, issue_call};

/// A hook that cuts the first connection the client dials after the proxy has it relayed, and lets the client see
/// it closed before it writes; every later connection passes.
fn cutting_the_first_dial(proxy: &Arc<Proxy>, dials: &Arc<AtomicUsize>) -> AfterDial {
    let (proxy, dials) = (Arc::clone(proxy), Arc::clone(dials));
    Arc::new(move |dialed| {
        let (proxy, dials) = (Arc::clone(&proxy), Arc::clone(&dials));
        Box::pin(async move {
            if dials.fetch_add(1, Ordering::SeqCst) == 0 {
                proxy.until_relaying(1).await;
                proxy.cut_connections();
                dialed.until_closed().await;
            }
        })
    })
}

async fn a_call_whose_first_connection_is_cut_before_its_first_write_runs_once(
    call: impl FnOnce(&str) -> Result<Call, Box<dyn std::error::Error>>,
    tag: &str,
    answered: impl FnOnce(ostrel_sdk::Completion) -> Result<String, Box<dyn std::error::Error>>,
    expected: impl FnOnce(&str) -> String,
) -> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let responder = cluster.responder(0, "warehouse", 2)?;
    responder.until_ready(GRACE).await?;
    let proxy = Arc::new(Proxy::start(vec![cluster.data_address(0)]).await?);
    let dials = Arc::new(AtomicUsize::new(0));
    let caller = cluster
        .client_through_hooked(&proxy.endpoint(), 0, cutting_the_first_dial(&proxy, &dials))
        .await?;
    let order = Behaviour::Answer.order_id(tag);

    let completion = bounded("the call ending", GRACE, caller.call(call(&order)?)).await?;

    assert_eq!(answered(completion)?, expected(&order));
    assert_eq!(
        dials.load(Ordering::SeqCst),
        2,
        "the cut dial and the fresh one"
    );
    assert_eq!(proxy.accepted(), 2);
    responder.exactly(&format!("started {order}"), 1).await?;
    let admitted = written_with_every_call_counted(&cluster).await?;
    assert_eq!((admitted.admitted, admitted.ended), (1.0, 1.0));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_without_a_key_whose_first_connection_is_cut_before_its_first_write_runs_once()
-> Test {
    Box::pin(
        a_call_whose_first_connection_is_cut_before_its_first_write_runs_once(
            |order| issue_call(order, LONG_CALL),
            "break-unkeyed",
            invoice_of,
            invoice_number,
        ),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_with_a_key_whose_first_connection_is_cut_before_its_first_write_runs_once() -> Test
{
    Box::pin(
        a_call_whose_first_connection_is_cut_before_its_first_write_runs_once(
            |order| create_call_within(order, "SKU-1", LONG_CALL),
            "break-keyed",
            order_of,
            str::to_owned,
        ),
    )
    .await
}
