//! A call whose admission meets a Backend that does not answer is retried by its node until the call's
//! deadline, as a replay of the same call id.

use std::time::Duration;

use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_proto::ostrel::gateway::v1::{Executed as WireExecuted, OutcomeCode as WireCode};

use crate::support::{Test, cluster_with, failed, invoice_of, issue_call, options, summed};

const BACKEND_ERRORS: &str = "ostrel_backend_errors_total";
const ADMIT: &[(&str, &str)] = &[("method", "admit")];

async fn until_a_node_failed_an_admission(cluster: &ostrel_e2e::cluster::Cluster) -> Test {
    until("a node failing an admission", GRACE, || async {
        let failures = summed(cluster, BACKEND_ERRORS, ADMIT).await.ok()?;
        (failures >= 1.0).then_some(())
    })
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_sent_while_redis_does_not_answer_is_admitted_once_when_it_answers_again_and_ends_ok()
-> Test {
    let cluster = cluster_with(options(2)).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = "o-admission-retried";
    cluster.redis.pause().await?;

    let resume = async {
        until_a_node_failed_an_admission(&cluster).await?;
        cluster.redis.unpause().await?;
        Ok::<(), Box<dyn std::error::Error>>(())
    };
    let (completion, resumed) = tokio::join!(
        bounded(
            "the result",
            Duration::from_secs(60),
            caller.call(issue_call(order, Duration::from_secs(50))?)
        ),
        resume
    );
    resumed?;

    assert_eq!(
        invoice_of(completion?)?,
        ostrel_e2e::warehouse::invoice_number(order)
    );
    assert_eq!(responder.count(&format!("started {order}")), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_redis_that_does_not_answer_until_after_the_deadline_ends_the_call_internal_backend_ambiguous_by_the_deadline()
-> Test {
    let cluster = cluster_with(options(2)).await?;
    let _responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let timeout = Duration::from_secs(4);
    cluster.redis.pause().await?;

    let completion = bounded(
        "the end of the call",
        timeout + GRACE,
        caller.call(issue_call("o-admission-ambiguous", timeout)?),
    )
    .await;
    cluster.redis.unpause().await?;
    let failure = failed(completion?)?;

    assert_eq!(
        (
            failure.code(),
            failure.executed(),
            failure.detail_code().to_owned()
        ),
        (
            WireCode::Internal,
            WireExecuted::Unknown,
            "BACKEND_AMBIGUOUS".to_owned()
        )
    );
    Ok(())
}
