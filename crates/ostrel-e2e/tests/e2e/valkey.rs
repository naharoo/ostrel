//! The first acceptance criterion on Valkey in place of Redis.

use ostrel_e2e::cluster::ClusterOptions;
use ostrel_e2e::redis::Server;
use ostrel_e2e::warehouse::invoice_number;

use crate::support::{Test, cluster_with, invoice_of, issue_call, options};
use ostrel_e2e::wait::GRACE;

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_on_one_node_reaches_a_responder_on_another_node_through_valkey() -> Test {
    let cluster = cluster_with(ClusterOptions {
        server: Server::Valkey,
        ..options(3)
    })
    .await?;
    let responder = cluster.responder(1, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    responder.until_ready(GRACE).await?;

    let completion = caller
        .call(issue_call(
            "o-valkey",
            ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES,
        )?)
        .await;

    assert_eq!(invoice_of(completion)?, invoice_number("o-valkey"));
    responder.exactly("started o-valkey", 1).await?;
    assert_eq!(cluster.redis.server(), Server::Valkey);
    Ok(())
}
