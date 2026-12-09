//! A call whose stream the node refused because its connection carried one already is submitted again on a
//! connection of its own and runs once.

use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::node_config::Extra;
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::wait::{GRACE, bounded};
use ostrel_e2e::warehouse::{Behaviour, invoice_number};

use crate::support::{LONG_CALL, Test, cluster_with, invoice_of, issue_call, options};

#[tokio::test(flavor = "multi_thread")]
async fn a_call_the_node_refused_a_stream_for_ends_ok_on_a_fresh_connection_and_runs_once() -> Test
{
    let cluster = cluster_with(ClusterOptions {
        extra: Extra {
            listener_max_concurrent_streams: Some(1),
            ..Extra::default()
        },
        ..options(1)
    })
    .await?;
    let responder = cluster.responder(0, "warehouse", 2)?;
    let direct = cluster.client(0).await?;
    cluster.until_serving(&direct).await?;
    let relay = Proxy::start(vec![cluster.data_address(0)]).await?;
    let caller = cluster.client_through(&relay.endpoint(), 0).await?;
    let first = Behaviour::Answer.order_id("refused-1");
    let second = Behaviour::Answer.order_id("refused-2");
    let first_call = issue_call(&first, LONG_CALL)?;
    let second_call = issue_call(&second, LONG_CALL)?;
    relay.hold_replies_until_streams_opened(2);

    let (first_ended, second_ended) = Box::pin(bounded("both calls ending", GRACE, async {
        tokio::join!(caller.call(first_call), caller.call(second_call))
    }))
    .await
    .map_err(|stalled| format!("{stalled}; the relay gave up on: {:?}", relay.stalls()))?;

    assert_eq!(invoice_of(first_ended)?, invoice_number(&first));
    assert_eq!(invoice_of(second_ended)?, invoice_number(&second));
    assert_eq!(
        relay.accepted(),
        2,
        "the connection both calls were written on, and the one the refused call was submitted again on"
    );
    responder.exactly(&format!("started {first}"), 1).await?;
    responder.exactly(&format!("started {second}"), 1).await?;
    Ok(())
}
