//! A call whose admission meets a Backend that does not answer is retried by its node until the call's
//! deadline, as a replay of the same call id.

use std::time::{Duration, Instant};

use ostrel_core::admission::admit_retry::BACKOFF_CAP;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_proto::ostrel::gateway::v1::{Executed as WireExecuted, OutcomeCode as WireCode};

use crate::support::{Test, cluster_with, failed, invoice_of, issue_call, options, summed};

/// A cluster whose ops that retry at admission may try ten times, half a second apart.
fn retrying_admission(nodes: usize) -> ostrel_e2e::cluster::ClusterOptions {
    let mut cluster = options(nodes);
    cluster.extra.options.retry = Some(ostrel_e2e::config_options::RetrySpec {
        max_attempts: 10,
        initial: Duration::from_millis(500),
        multiplier: 1,
        max: Duration::from_millis(500),
        jitter: ostrel_proto::ostrel::Jitter::None,
        max_redeliveries: None,
        prefer_different_responder: None,
    });
    cluster
}

const BACKEND_ERRORS: &str = "ostrel_backend_errors_total";
const ADMIT: &[(&str, &str)] = &[("method", "admit")];

/// The tries a node makes of an admission whose policy does not retry an unavailable Backend before it gives
/// up. Every failed try of a paused Redis takes the command timeout of the node's Backend, which is two
/// seconds, so a wait for more failed tries is given room for each of them.
const TRIES_WITHOUT_A_RETRY_POLICY: f64 = 3.0;
const FAILED_TRY: Duration = Duration::from_secs(3);

async fn until_a_node_failed_more_tries_than_a_call_without_a_retry_policy_makes(
    cluster: &ostrel_e2e::cluster::Cluster,
) -> Test {
    until("a node failing a fourth admission", GRACE * 3, || async {
        let failures = summed(cluster, BACKEND_ERRORS, ADMIT).await.ok()?;
        (failures > TRIES_WITHOUT_A_RETRY_POLICY).then_some(())
    })
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_sent_while_redis_does_not_answer_is_admitted_once_when_it_answers_again_and_ends_ok()
-> Test {
    let cluster = cluster_with(retrying_admission(2)).await?;
    let responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = "o-admission-retried";
    cluster.redis.pause().await?;

    let resume = async {
        until_a_node_failed_more_tries_than_a_call_without_a_retry_policy_makes(&cluster).await?;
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
    let cluster = cluster_with(retrying_admission(2)).await?;
    let _responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let timeout = FAILED_TRY * 5;
    cluster.redis.pause().await?;

    let sent = Instant::now();
    let completion = bounded(
        "the end of the call",
        timeout + GRACE,
        caller.call(issue_call("o-admission-ambiguous", timeout)?),
    )
    .await;
    let waited = sent.elapsed();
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
    assert!(
        summed(&cluster, BACKEND_ERRORS, ADMIT).await? > TRIES_WITHOUT_A_RETRY_POLICY,
        "the node kept trying past the tries a call without a retry policy makes"
    );
    assert!(
        waited + BACKOFF_CAP >= timeout,
        "the call ended after {waited:?}, more than a backoff before its deadline of {timeout:?}"
    );
    Ok(())
}
