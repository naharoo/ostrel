//! A call whose admission meets a Backend that does not answer is retried by its node until the call's
//! deadline, as a replay of the same call id.
//!
//! That the retries end at the deadline and not before is not asserted here, where it could only be read from
//! elapsed real time: the paused-clock test `the_call_deadline_caps_the_budget` of `ostrel-core`'s admission
//! retry tests pins it, on an injected clock, to exactly the deadline.

use std::time::Duration;

use ostrel_e2e::wait::{CALL_TIMEOUT_NO_DELAY_REACHES, bounded, until};
use ostrel_proto::ostrel::gateway::v1::{Executed as WireExecuted, OutcomeCode as WireCode};

use crate::support::{Test, cluster_with, failed, invoice_of, issue_call, options, summed};

/// How long a node waits for the answer of a Backend command that the relay holds: the one real-time quantity
/// these scenarios are about, which a held relay never answers within.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(1);

/// A cluster whose nodes reach Redis through relays the scenario holds, and whose ops that retry at admission
/// may try a thousand times, half a second apart: only the call's deadline ends the retries.
fn retrying_admission(nodes: usize) -> ostrel_e2e::cluster::ClusterOptions {
    let mut cluster = options(nodes);
    cluster.extra.redis_relay = true;
    cluster.extra.redis_command_timeout = Some(COMMAND_TIMEOUT);
    cluster
        .extra
        .sections
        .push("caps:\n  max_retry_attempts: 1000\n".to_owned());
    cluster.extra.options.retry = Some(ostrel_e2e::config_options::RetrySpec {
        max_attempts: 1000,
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
/// up.
const TRIES_WITHOUT_A_RETRY_POLICY: f64 = 3.0;
/// Four failed tries last four command timeouts and the backoffs between them, which the load of the machine
/// stretches: the bound of the wait for them.
const FOUR_FAILED_TRIES: Duration = Duration::from_secs(60);

fn relays(cluster: &ostrel_e2e::cluster::Cluster) -> Vec<&ostrel_e2e::proxy::Proxy> {
    let relays: Vec<_> = cluster
        .nodes
        .iter()
        .filter_map(|node| node.redis_relay())
        .collect();
    assert_eq!(relays.len(), cluster.nodes.len());
    relays
}

async fn until_a_node_failed_more_tries_than_a_call_without_a_retry_policy_makes(
    cluster: &ostrel_e2e::cluster::Cluster,
) -> Test {
    until(
        "a node failing a fourth admission",
        FOUR_FAILED_TRIES,
        || async {
            let failures = summed(cluster, BACKEND_ERRORS, ADMIT).await.ok()?;
            (failures > TRIES_WITHOUT_A_RETRY_POLICY).then_some(())
        },
    )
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
    let relays = relays(&cluster);
    for relay in &relays {
        relay.hold().await;
    }

    let resume = async {
        until_a_node_failed_more_tries_than_a_call_without_a_retry_policy_makes(&cluster).await?;
        for relay in &relays {
            relay.release();
        }
        Ok::<(), Box<dyn std::error::Error>>(())
    };
    let (completion, resumed) = tokio::join!(
        bounded(
            "the result",
            CALL_TIMEOUT_NO_DELAY_REACHES,
            caller.call(issue_call(order, CALL_TIMEOUT_NO_DELAY_REACHES)?)
        ),
        resume
    );
    resumed?;

    assert_eq!(
        invoice_of(completion?)?,
        ostrel_e2e::warehouse::invoice_number(order)
    );
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

/// The call's own deadline, on the node's clock, is the only thing that ends the retries here (the attempts are
/// unlimited), so the scenario's length is that deadline. How many tries fit before it is no assertion: it
/// depends on the load of the machine.
const DEADLINE: Duration = Duration::from_secs(20);

#[tokio::test(flavor = "multi_thread")]
async fn a_redis_that_does_not_answer_until_after_the_deadline_ends_the_call_internal_backend_ambiguous_by_the_deadline()
-> Test {
    let cluster = cluster_with(retrying_admission(2)).await?;
    let _responder = cluster.responder(1, "warehouse", 2)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let relays = relays(&cluster);
    for relay in &relays {
        relay.hold().await;
    }

    let completion = bounded(
        "the end of the call",
        DEADLINE + FOUR_FAILED_TRIES,
        caller.call(issue_call("o-admission-ambiguous", DEADLINE)?),
    )
    .await;
    for relay in &relays {
        relay.release();
    }
    let tries = summed(&cluster, BACKEND_ERRORS, ADMIT).await?;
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
        tries >= 1.0,
        "the admission failed at least once before the deadline ended the call: {tries}"
    );
    Ok(())
}
