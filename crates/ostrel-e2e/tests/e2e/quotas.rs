//! The quotas of an op: a call past one is `THROTTLED` and writes nothing, a `retry_after` that is honoured is
//! admitted, a concurrency slot is held by the call and not by its node, and a node that enforces a quota
//! locally holds its share of it and only that. The cluster's quotas are written in its config, on the manual
//! clock of the nodes, so that every `retry_after` is exact.
//!
//! The ops are `Invoices/Issue`, which no contract gives a retry or a key, and `Orders/Create`, which keys its
//! calls by `order_id`.

use std::time::Duration;

use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::{Call, Client, Completion, Executed, OutcomeCode};

use crate::support::{
    Test, accepted, cluster_with, create_call, failed, issue_call, options, written,
};

const ISSUE: &str = "acme.billing.v1.Invoices/Issue";
const CREATE: &str = "acme.orders.v1.Orders/Create";
const CALL_TIMEOUT: Duration = Duration::from_mins(30);
const SPENT: (OutcomeCode, Executed, &str) = (OutcomeCode::Throttled, Executed::No, "");

fn quotas_section(quotas: &str) -> String {
    format!("quotas:\n{quotas}")
}

fn rate_quota(name: &str, op: &str, rate_per_second: u32, burst: u32, mode: &str) -> String {
    format!(
        "  - name: {name}\n    ops: [\"{op}\"]\n    kind: rate\n    key: \"client.id\"\n    \
         rate_per_second: {rate_per_second}\n    burst: {burst}\n    mode: {mode}\n"
    )
}

fn slots_quota(name: &str, op: &str, max_in_flight: u32) -> String {
    format!(
        "  - name: {name}\n    ops: [\"{op}\"]\n    kind: concurrency\n    key: \"client.id\"\n    \
         max_in_flight: {max_in_flight}\n"
    )
}

fn quota_options(nodes: usize, quotas: &str, config: ConfigOptions) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                op_timeout: Some(CALL_TIMEOUT),
                ..config
            },
            sections: vec![quotas_section(quotas)],
            log_level: Some("debug".to_owned()),
            ..Extra::default()
        },
        timing: Timing {
            sweep_interval: Duration::from_millis(100),
            ..Timing::default()
        },
        ..options(nodes)
    }
}

fn issue(order: &str) -> Result<Call, Box<dyn std::error::Error>> {
    issue_call(&Behaviour::Answer.order_id(order), CALL_TIMEOUT)
}

type Ended = (OutcomeCode, Executed, String, Option<Duration>);

async fn ended(client: &Client, call: Call) -> Result<Ended, Box<dyn std::error::Error>> {
    let completion = bounded("the call ending", GRACE * 4, client.call(call)).await?;
    Ok(match completion {
        Completion::Response(_) => (OutcomeCode::Ok, Executed::Yes, String::new(), None),
        other @ (Completion::Declared(_) | Completion::Failed(_)) => {
            let failure = failed(other)?;
            (
                failure.code(),
                failure.executed(),
                failure.detail_code().to_owned(),
                failure.retry_after(),
            )
        }
    })
}

fn ok() -> Ended {
    (OutcomeCode::Ok, Executed::Yes, String::new(), None)
}

fn throttled(retry_after: Duration) -> Ended {
    (SPENT.0, SPENT.1, SPENT.2.to_owned(), Some(retry_after))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_burst_across_two_nodes_admits_exactly_the_budget_is_throttled_with_a_retry_after_and_writes_no_call()
-> Test {
    let cluster = cluster_with(quota_options(
        2,
        &rate_quota("issue-rate", ISSUE, 1, 5, "exact"),
        ConfigOptions::default(),
    ))
    .await?;
    let _responder = cluster.responder(0, "warehouse", 8)?;
    let (first, second) = (cluster.client(0).await?, cluster.client(1).await?);
    cluster.until_serving(&first).await?;

    let burst = tokio::join!(
        ended(&first, issue("b0")?),
        ended(&second, issue("b1")?),
        ended(&first, issue("b2")?),
        ended(&second, issue("b3")?),
        ended(&first, issue("b4")?),
        ended(&second, issue("b5")?),
        ended(&first, issue("b6")?),
        ended(&second, issue("b7")?),
    );
    let burst = [
        burst.0?, burst.1?, burst.2?, burst.3?, burst.4?, burst.5?, burst.6?, burst.7?,
    ];
    let admitted_after_the_burst = written(&cluster).await?;
    let more = [
        ended(&first, issue("later-0")?).await?,
        ended(&second, issue("later-1")?).await?,
    ];
    let after_the_throttled = written(&cluster).await?;

    let spent = burst
        .iter()
        .filter(|ended| ended.0 == OutcomeCode::Throttled)
        .count();
    assert_eq!(burst.iter().filter(|ended| **ended == ok()).count(), 5);
    assert_eq!(spent, 3);
    assert!(
        burst
            .iter()
            .all(|ended| *ended == ok() || *ended == throttled(Duration::from_secs(1))),
        "{burst:?}"
    );
    assert_eq!(
        more,
        [
            throttled(Duration::from_secs(1)),
            throttled(Duration::from_secs(1))
        ]
    );
    assert_eq!(admitted_after_the_burst.admitted, 5.0);
    assert_eq!(
        after_the_throttled, admitted_after_the_burst,
        "a throttled call writes nothing"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_after_that_is_honoured_is_admitted_and_one_microsecond_before_it_is_not() -> Test {
    let cluster = cluster_with(quota_options(
        1,
        &rate_quota("issue-rate", ISSUE, 1, 1, "exact"),
        ConfigOptions::default(),
    ))
    .await?;
    let _responder = cluster.responder(0, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let first = ended(&caller, issue("h0")?).await?;
    let spent = ended(&caller, issue("h1")?).await?;

    cluster
        .advance_clock(Duration::from_secs(1) - Duration::from_micros(1))
        .await?;
    let one_microsecond_early = ended(&caller, issue("h2")?).await?;
    cluster.advance_clock(Duration::from_micros(1)).await?;
    let on_time = ended(&caller, issue("h3")?).await?;

    assert_eq!(first, ok());
    assert_eq!(spent, throttled(Duration::from_secs(1)));
    assert_eq!(one_microsecond_early, throttled(Duration::from_micros(1)));
    assert_eq!(on_time, ok());
    Ok(())
}

async fn until_a_node_waits_a_throttle_out(cluster: &Cluster) -> Test {
    until("an admission waiting out its throttle", GRACE, || async {
        cluster
            .nodes
            .iter()
            .any(|node| {
                node.logs
                    .lines()
                    .iter()
                    .any(|line| line.contains("the admission was throttled; it is tried again"))
            })
            .then_some(())
    })
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_policy_that_retries_throttled_waits_the_throttle_out_at_admission_and_the_call_ends_ok()
-> Test {
    let cluster = cluster_with(quota_options(
        1,
        &rate_quota("issue-rate", ISSUE, 1, 1, "exact"),
        ConfigOptions {
            retry_throttled: true,
            ..ConfigOptions::default()
        },
    ))
    .await?;
    let responder = cluster.responder(0, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    assert_eq!(ended(&caller, issue("w0")?).await?, ok());
    let waiting = ended(&caller, issue("w1")?);

    let advancing = async {
        until_a_node_waits_a_throttle_out(&cluster).await?;
        cluster.advance_clock(Duration::from_secs(1)).await?;
        Ok::<(), Box<dyn std::error::Error>>(())
    };
    let (waited, advanced) = tokio::join!(waiting, advancing);
    advanced?;

    assert_eq!(waited?, ok());
    assert_eq!(
        responder.count(&format!("started {}", Behaviour::Answer.order_id("w1"))),
        1
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_policy_that_retries_throttled_ends_the_call_throttled_by_its_deadline_when_the_quota_does_not_recover()
-> Test {
    let cluster = cluster_with(quota_options(
        1,
        &rate_quota("issue-rate", ISSUE, 1, 1, "exact"),
        ConfigOptions {
            retry_throttled: true,
            ..ConfigOptions::default()
        },
    ))
    .await?;
    let _responder = cluster.responder(0, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    assert_eq!(ended(&caller, issue("d0")?).await?, ok());

    let short = issue_call(&Behaviour::Answer.order_id("d1"), Duration::from_secs(3))?;
    let result = ended(&caller, short).await?;

    assert_eq!(result, throttled(Duration::from_secs(1)));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_concurrency_slot_outlives_its_admitting_node_and_is_free_when_its_call_ends() -> Test {
    let mut cluster = cluster_with(quota_options(
        2,
        &slots_quota("issue-slots", ISSUE, 1),
        ConfigOptions::default(),
    ))
    .await?;
    let mut responder = cluster.responder(1, "warehouse", 4)?;
    let first = cluster.client(0).await?;
    let survivor = cluster.client(1).await?;
    cluster.until_serving(&survivor).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("slot");
    let handle = accepted(&first, issue_call(&order, CALL_TIMEOUT)?).await?;
    responder
        .event("the call starting", &format!("started {order}"), GRACE)
        .await?;

    cluster.nodes[0].kill().await?;
    let while_held = ended(&survivor, issue("while-held")?).await?;
    responder.release("held").await?;
    let call_id = handle.call_id();
    until("the call ending", GRACE, || async {
        let status = crate::support::recorded(&cluster, 1, call_id).await.ok()?;
        status.outcome.is_some().then_some(())
    })
    .await?;
    let after = ended(&survivor, issue("after")?).await?;

    assert_eq!(while_held, throttled(Duration::ZERO));
    assert_eq!(after, ok());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dedup_attach_is_not_throttled_by_concurrency_where_another_call_is() -> Test {
    let cluster = cluster_with(quota_options(
        2,
        &slots_quota("create-slots", CREATE, 1),
        ConfigOptions::default(),
    ))
    .await?;
    let mut responder = cluster.responder(0, "warehouse", 4)?;
    let (first, second) = (cluster.client(0).await?, cluster.client(1).await?);
    cluster.until_serving(&first).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("keyed");
    let original = accepted(&first, create_call(&order, CALL_TIMEOUT)?).await?;
    responder
        .event("the call starting", &format!("started {order}"), GRACE)
        .await?;

    let duplicate = accepted(&second, create_call(&order, CALL_TIMEOUT)?).await?;
    let (original_id, duplicate_id) = (original.call_id(), duplicate.call_id());
    let other = ended(
        &second,
        create_call(&Behaviour::Answer.order_id("other"), CALL_TIMEOUT)?,
    )
    .await?;
    responder.release("held").await?;
    let first_result = bounded("the original ending", GRACE, original.result()).await?;
    let second_result = bounded("the duplicate ending", GRACE, duplicate.result()).await?;

    assert_eq!(duplicate_id, original_id);
    assert_eq!(other, throttled(Duration::ZERO));
    assert!(
        matches!(first_result, Completion::Response(_)),
        "{first_result:?}"
    );
    assert!(
        matches!(second_result, Completion::Response(_)),
        "{second_result:?}"
    );
    assert_eq!(responder.count(&format!("started {order}")), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dedup_attach_spends_the_rate_of_its_key_and_the_next_new_call_is_throttled() -> Test {
    let cluster = cluster_with(quota_options(
        1,
        &rate_quota("create-rate", CREATE, 1, 2, "exact"),
        ConfigOptions::default(),
    ))
    .await?;
    let mut responder = cluster.responder(0, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("rate");
    let original = accepted(&caller, create_call(&order, CALL_TIMEOUT)?).await?;
    responder
        .event("the call starting", &format!("started {order}"), GRACE)
        .await?;

    let duplicate = accepted(&caller, create_call(&order, CALL_TIMEOUT)?).await?;
    let (original_id, duplicate_id) = (original.call_id(), duplicate.call_id());
    let new = ended(
        &caller,
        create_call(&Behaviour::Answer.order_id("new"), CALL_TIMEOUT)?,
    )
    .await?;
    responder.release("held").await?;
    bounded("the original ending", GRACE, original.result()).await?;

    assert_eq!(duplicate_id, original_id);
    assert_eq!(new, throttled(Duration::from_secs(1)));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_quota_holds_each_node_to_its_share_of_the_budget_and_the_cluster_to_the_sum_of_them()
-> Test {
    let cluster = cluster_with(quota_options(
        2,
        &rate_quota("issue-rate", ISSUE, 10, 4, "local"),
        ConfigOptions::default(),
    ))
    .await?;
    let _responder = cluster.responder(0, "warehouse", 8)?;
    let (first, second) = (cluster.client(0).await?, cluster.client(1).await?);
    cluster.until_serving(&first).await?;

    let mut on_first = Vec::new();
    let mut on_second = Vec::new();
    for call in 0..3 {
        on_first.push(ended(&first, issue(&format!("l-first-{call}"))?).await?);
        on_second.push(ended(&second, issue(&format!("l-second-{call}"))?).await?);
    }

    let share = [ok(), ok(), throttled(Duration::from_millis(200))];
    assert_eq!(on_first, share);
    assert_eq!(on_second, share);
    assert_eq!(
        written(&cluster).await?.admitted,
        4.0,
        "the burst of four, and no more"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_housekeeping_sweep_deletes_a_spent_rate_key_and_leaves_one_that_can_still_throttle()
-> Test {
    let cluster = cluster_with(quota_options(
        1,
        &rate_quota("issue-rate", ISSUE, 1, 1, "exact"),
        ConfigOptions::default(),
    ))
    .await?;
    let _responder = cluster.responder(0, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    ended(&caller, issue("s0")?).await?;
    let held = cluster.redis.keys("*quota:rate:*").await?;

    cluster.advance_clock(Duration::from_millis(500)).await?;
    cluster.until_sweeps_passed().await?;
    let still_throttling = cluster.redis.keys("*quota:rate:*").await?;
    cluster.advance_clock(Duration::from_secs(1)).await?;
    cluster.until_sweeps_passed().await?;
    let spent = cluster.redis.keys("*quota:rate:*").await?;

    assert_eq!(held, still_throttling);
    assert_ne!(held, Vec::<String>::new());
    assert_eq!(spent, Vec::<String>::new());
    Ok(())
}
