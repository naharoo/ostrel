//! A call whose order id asks for it makes its handler report how long the handler ran, which is how a benchmark
//! tells a call's time from its handler's.

use ostrel_contract_fixtures::billing_contract::Invoices;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::{Behaviour, invoice_number, timed_order_id};

use crate::support::{
    LONG_CALL, Test, accepted, cluster_serving_contracts, invoice_of, issue_call,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_timed_call_has_its_handler_report_the_nanoseconds_it_ran_and_a_plain_call_after_it_reports_none()
-> Test {
    let cluster = cluster_serving_contracts(1).await?;
    let responder = cluster.responder(0, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;
    cluster.until_credits_advertised(Invoices::ISSUE, 1).await?;
    let timed = timed_order_id("o-timed");
    let plain = Behaviour::Answer.order_id("o-plain");

    for order in [&timed, &plain] {
        let handle = accepted(&caller, issue_call(order, LONG_CALL)?).await?;
        let completion = bounded("the call ending", GRACE, handle.result()).await?;
        assert_eq!(invoice_of(completion)?, invoice_number(order));
    }

    let lines = responder.settled_lines("handled ").await?;
    let [line] = lines.as_slice() else {
        panic!("one handler time was expected, the responder said {lines:?}");
    };
    let nanoseconds = line
        .strip_prefix(&format!("handled {timed} "))
        .ok_or_else(|| format!("the line `{line}` is not the handler time of `{timed}`"))?;
    nanoseconds.parse::<u64>().map_err(|error| {
        format!("`{nanoseconds}` of `{line}` is no count of nanoseconds: {error}")
    })?;
    Ok(())
}
