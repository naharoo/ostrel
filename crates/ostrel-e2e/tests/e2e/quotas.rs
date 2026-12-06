//! The quotas of an op: a call past one is `THROTTLED` and writes nothing, a `retry_after` that is honoured is
//! admitted, a concurrency slot is held by the call and not by its node, and a node that enforces a quota
//! locally holds its share of it and only that. The cluster's quotas are written in its config, on the manual
//! clock of the nodes, so that every `retry_after` is exact.
//!
//! The ops are `Orders/Move`, which no contract gives a retry or a key (the probe of `until_serving` calls
//! `Invoices/Issue`, which a quota there would starve), and `Orders/Create`, which keys its calls by `order_id`.

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use ostrel_backend::types::SweepKind;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::{Authz, ClientSpec, ConfigOptions};
use ostrel_e2e::node_config::{CLIENT_ID, Extra, Timing};
use ostrel_e2e::retry_wait::Wait;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::{Call, Client, Completion, Executed, OutcomeCode};

use crate::support::{
    Test, accepted, cluster_with, create_call, failed, move_call, options, written,
};

const MOVE: &str = "acme.orders.v1.Orders/Move";
const CREATE: &str = "acme.orders.v1.Orders/Create";
const OTHER_CLIENT: &str = "e2e-other";
const CALL_TIMEOUT: Duration = Duration::from_mins(30);
/// A rate so slow that what the real time of a scenario refills of it is nothing: a token takes this long.
const TOKEN: Duration = Duration::from_secs(1000);
const SLOW_RATE: f64 = 0.001;
const WHOLE: Duration = TOKEN;
/// How far the clock goes to leave a throttled call a hundred seconds to wait, and what is left of the token.
const EARLY: Duration = Duration::from_mins(15);
const REST: Duration = Duration::from_secs(100);
/// How far the clock goes to leave a quota's state with a minute before it could not throttle any more.
const NEARLY: Duration = Duration::from_secs(940);
/// How far the clock goes from there to pass the token, with a margin for the real time a scenario takes.
const PAST_THE_TOKEN: Duration = Duration::from_secs(120);
/// The interval of a node's share of the local quota: a rate of 0.01 a second between two nodes.
const LOCAL_SHARE: Duration = Duration::from_secs(200);
/// When the scenario of this process began. The nodes read the manual clock as an offset on their own time,
/// which flows while a scenario runs, so a `retry_after` is the time to wait less the real time that ran since
/// its state was written, which is at most the time since the scenario began.
static SCENARIO_BEGAN: LazyLock<Instant> = LazyLock::new(Instant::now);

fn quotas_section(quotas: &str) -> String {
    format!("quotas:\n{quotas}")
}

fn rate_quota(name: &str, op: &str, rate_per_second: f64, burst: u32, mode: &str) -> String {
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
    LazyLock::force(&SCENARIO_BEGAN);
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
            lease_ttl: Duration::from_hours(2),
            ..Timing::default()
        },
        ..options(nodes)
    }
}

fn moved(tag: &str) -> Result<Call, Box<dyn std::error::Error>> {
    move_call(&Behaviour::Answer, tag, CALL_TIMEOUT)
}

type Ended = (OutcomeCode, Executed, String, Wait);

/// How the call ended, a throttle's `retry_after` being read against `whole`, the wait it was spent for: it is
/// `Whole` when it falls short of `whole` by no more than the real time the scenario has run.
async fn ended(
    client: &Client,
    call: Call,
    whole: Duration,
) -> Result<Ended, Box<dyn std::error::Error>> {
    ended_with(client, call, whole, false).await
}

/// As [`ended`] for a call made at the same time as others from other nodes: each reads its node's clock before
/// the Backend applies it, in an order of its own, so the wait may also exceed `whole` by the real time that ran.
async fn ended_among_others(
    client: &Client,
    call: Call,
    whole: Duration,
) -> Result<Ended, Box<dyn std::error::Error>> {
    ended_with(client, call, whole, true).await
}

async fn ended_with(
    client: &Client,
    call: Call,
    whole: Duration,
    among_others: bool,
) -> Result<Ended, Box<dyn std::error::Error>> {
    let completion = bounded("the call ending", GRACE * 4, client.call(call)).await?;
    let ran = SCENARIO_BEGAN.elapsed();
    let skew = if among_others { ran } else { Duration::ZERO };
    Ok(match completion {
        Completion::Response(_) => ok(),
        other @ (Completion::Declared(_) | Completion::Failed(_)) => {
            let failure = failed(other)?;
            (
                failure.code(),
                failure.executed(),
                failure.detail_code().to_owned(),
                Wait::of(failure.retry_after(), whole, ran, skew),
            )
        }
    })
}

fn ok() -> Ended {
    (OutcomeCode::Ok, Executed::Yes, String::new(), Wait::None)
}

fn throttled(wait: Wait) -> Ended {
    (OutcomeCode::Throttled, Executed::No, String::new(), wait)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_burst_across_two_nodes_admits_exactly_the_budget_is_throttled_with_a_retry_after_and_writes_no_call()
-> Test {
    let cluster = cluster_with(quota_options(
        2,
        &rate_quota("move-rate", MOVE, SLOW_RATE, 5, "exact"),
        ConfigOptions::default(),
    ))
    .await?;
    let _responder = cluster.responder(0, "warehouse", 8)?;
    let (first, second) = (cluster.client(0).await?, cluster.client(1).await?);
    cluster.until_serving(&first).await?;
    let baseline = written(&cluster).await?;

    let burst = tokio::join!(
        ended_among_others(&first, moved("b0")?, WHOLE),
        ended_among_others(&second, moved("b1")?, WHOLE),
        ended_among_others(&first, moved("b2")?, WHOLE),
        ended_among_others(&second, moved("b3")?, WHOLE),
        ended_among_others(&first, moved("b4")?, WHOLE),
        ended_among_others(&second, moved("b5")?, WHOLE),
        ended_among_others(&first, moved("b6")?, WHOLE),
        ended_among_others(&second, moved("b7")?, WHOLE),
    );
    let burst = [
        burst.0?, burst.1?, burst.2?, burst.3?, burst.4?, burst.5?, burst.6?, burst.7?,
    ];
    let admitted_after_the_burst = written(&cluster).await?;
    let more = [
        ended(&first, moved("later-0")?, WHOLE).await?,
        ended(&second, moved("later-1")?, WHOLE).await?,
    ];
    let after_the_throttled = written(&cluster).await?;

    assert!(
        SCENARIO_BEGAN.elapsed() < TOKEN,
        "no token is refilled in the real time the scenario ran"
    );
    let spent = burst
        .iter()
        .filter(|ended| ended.0 == OutcomeCode::Throttled)
        .count();
    assert_eq!(burst.iter().filter(|ended| **ended == ok()).count(), 5);
    assert_eq!(spent, 3);
    assert!(
        burst
            .iter()
            .all(|ended| *ended == ok() || *ended == throttled(Wait::Whole)),
        "{burst:?}"
    );
    assert_eq!(more, [throttled(Wait::Whole), throttled(Wait::Whole)]);
    assert_eq!(admitted_after_the_burst.admitted - baseline.admitted, 5.0);
    assert_eq!(
        after_the_throttled, admitted_after_the_burst,
        "a throttled call writes nothing"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn two_clients_are_held_to_one_quota_by_their_own_keys_and_spend_none_of_each_others() -> Test
{
    let config = ConfigOptions {
        clients: vec![
            ConfigOptions::default().clients.remove(0),
            ClientSpec::with_secret(OTHER_CLIENT, "other-secret")?,
        ],
        authz: Authz {
            call: Authz::clients_only(&[CLIENT_ID, OTHER_CLIENT]),
            ..Authz::default()
        },
        ..ConfigOptions::default()
    };
    let cluster = cluster_with(quota_options(
        2,
        &rate_quota("move-rate", MOVE, SLOW_RATE, 1, "exact"),
        config,
    ))
    .await?;
    let _responder = cluster.responder(0, "warehouse", 4)?;
    let mine = cluster.client(0).await?;
    let theirs = cluster.client_as(1, OTHER_CLIENT).await?;
    cluster.until_serving(&mine).await?;

    let answers = [
        ended(&mine, moved("k0")?, WHOLE).await?,
        ended(&mine, moved("k1")?, WHOLE).await?,
        ended(&theirs, moved("k2")?, WHOLE).await?,
        ended(&theirs, moved("k3")?, WHOLE).await?,
    ];

    assert_eq!(
        answers,
        [ok(), throttled(Wait::Whole), ok(), throttled(Wait::Whole)]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_after_that_is_honoured_is_admitted_and_before_it_is_over_the_call_is_throttled_again()
-> Test {
    let cluster = cluster_with(quota_options(
        1,
        &rate_quota("move-rate", MOVE, SLOW_RATE, 1, "exact"),
        ConfigOptions::default(),
    ))
    .await?;
    let _responder = cluster.responder(0, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let first = ended(&caller, moved("h0")?, WHOLE).await?;
    let spent = ended(&caller, moved("h1")?, WHOLE).await?;

    cluster.advance_clock(EARLY).await?;
    let before_it_is_over = ended(&caller, moved("h2")?, REST).await?;
    cluster.advance_clock(REST).await?;
    let when_it_is_over = ended(&caller, moved("h3")?, WHOLE).await?;

    assert_eq!(first, ok());
    assert_eq!(spent, throttled(Wait::Whole));
    assert_eq!(before_it_is_over, throttled(Wait::Whole));
    assert_eq!(when_it_is_over, ok());
    Ok(())
}

fn a_node_waited_a_throttle_out(cluster: &Cluster) -> bool {
    cluster.nodes.iter().any(|node| {
        node.logs
            .lines()
            .iter()
            .any(|line| line.contains("the admission was throttled; it is tried again"))
    })
}

/// The interval of the quota the waiting scenario spends: short enough to be waited out in real time, since
/// the node waits out a throttle on its own clock and the manual clock moves only when a scenario says so.
const SHORT_INTERVAL_RATE: f64 = 0.5;

#[tokio::test(flavor = "multi_thread")]
async fn a_policy_that_retries_throttled_waits_the_throttle_out_at_admission_and_the_call_ends_ok()
-> Test {
    let cluster = cluster_with(quota_options(
        1,
        &rate_quota("move-rate", MOVE, SHORT_INTERVAL_RATE, 1, "exact"),
        ConfigOptions {
            retry_throttled: true,
            ..ConfigOptions::default()
        },
    ))
    .await?;
    let responder = cluster.responder(0, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let spending = accepted(&caller, moved("w0")?).await?;

    let waited = ended(&caller, moved("w1")?, WHOLE).await?;

    assert_eq!(waited, ok());
    assert!(
        a_node_waited_a_throttle_out(&cluster),
        "the second call was throttled and tried again"
    );
    assert_eq!(
        responder.count(&format!("started {}", Behaviour::Answer.order_id("w1"))),
        1
    );
    bounded("the first call ending", GRACE, spending.result()).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_policy_that_retries_throttled_ends_the_call_throttled_by_its_deadline_when_the_quota_does_not_recover()
-> Test {
    let cluster = cluster_with(quota_options(
        1,
        &rate_quota("move-rate", MOVE, SLOW_RATE, 1, "exact"),
        ConfigOptions {
            retry_throttled: true,
            ..ConfigOptions::default()
        },
    ))
    .await?;
    let _responder = cluster.responder(0, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    assert_eq!(ended(&caller, moved("d0")?, WHOLE).await?, ok());

    let short = move_call(&Behaviour::Answer, "d1", Duration::from_secs(3))?;
    let result = ended(&caller, short, WHOLE).await?;

    assert_eq!(result, throttled(Wait::Whole));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_concurrency_slot_outlives_its_admitting_node_and_is_free_when_its_call_ends() -> Test {
    let mut cluster = cluster_with(quota_options(
        2,
        &slots_quota("move-slots", MOVE, 1),
        ConfigOptions::default(),
    ))
    .await?;
    let mut responder = cluster.responder(1, "warehouse", 4)?;
    let first = cluster.client(0).await?;
    let survivor = cluster.client(1).await?;
    cluster.until_serving(&survivor).await?;
    let held = Behaviour::Gate("held".to_owned());
    let order = held.order_id("slot");
    let handle = accepted(&first, move_call(&held, "slot", CALL_TIMEOUT)?).await?;
    responder
        .event("the call starting", &format!("started {order}"), GRACE)
        .await?;

    cluster.nodes[0].kill().await?;
    let while_held = ended(&survivor, moved("while-held")?, WHOLE).await?;
    responder.release("held").await?;
    let call_id = handle.call_id();
    until("the call ending", GRACE, || async {
        let status = crate::support::recorded(&cluster, 1, call_id).await.ok()?;
        status.outcome.is_some().then_some(())
    })
    .await?;
    let after = ended(&survivor, moved("after")?, WHOLE).await?;

    assert_eq!(while_held, throttled(Wait::Zero));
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
        WHOLE,
    )
    .await?;
    responder.release("held").await?;
    let first_result = bounded("the original ending", GRACE, original.result()).await?;
    let second_result = bounded("the duplicate ending", GRACE, duplicate.result()).await?;

    assert_eq!(duplicate_id, original_id);
    assert_eq!(other, throttled(Wait::Zero));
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
        &rate_quota("create-rate", CREATE, SLOW_RATE, 2, "exact"),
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
        WHOLE,
    )
    .await?;
    responder.release("held").await?;
    bounded("the original ending", GRACE, original.result()).await?;

    assert_eq!(duplicate_id, original_id);
    assert_eq!(new, throttled(Wait::Whole));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_quota_holds_each_node_to_its_share_of_the_budget_and_the_cluster_to_the_sum_of_them()
-> Test {
    let cluster = cluster_with(quota_options(
        2,
        &rate_quota("move-rate", MOVE, 0.01, 4, "local"),
        ConfigOptions::default(),
    ))
    .await?;
    let _responder = cluster.responder(0, "warehouse", 8)?;
    let (first, second) = (cluster.client(0).await?, cluster.client(1).await?);
    cluster.until_serving(&first).await?;
    let baseline = written(&cluster).await?;

    let mut on_first = Vec::new();
    let mut on_second = Vec::new();
    for call in 0..3 {
        on_first.push(ended(&first, moved(&format!("l-first-{call}"))?, LOCAL_SHARE).await?);
        on_second.push(ended(&second, moved(&format!("l-second-{call}"))?, LOCAL_SHARE).await?);
    }

    let share = [ok(), ok(), throttled(Wait::Whole)];
    assert_eq!(on_first, share);
    assert_eq!(on_second, share);
    assert_eq!(
        written(&cluster).await?.admitted - baseline.admitted,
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
        &rate_quota("move-rate", MOVE, SLOW_RATE, 1, "exact"),
        ConfigOptions::default(),
    ))
    .await?;
    let _responder = cluster.responder(0, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    ended(&caller, moved("s0")?, WHOLE).await?;
    let held = cluster.redis.keys("*quota:rate:*").await?;

    cluster.advance_clock(NEARLY).await?;
    cluster.until_sweeps_passed(SweepKind::Quotas).await?;
    let still_throttling = cluster.redis.keys("*quota:rate:*").await?;
    cluster.advance_clock(PAST_THE_TOKEN).await?;
    cluster.until_sweeps_passed(SweepKind::Quotas).await?;
    let spent = cluster.redis.keys("*quota:rate:*").await?;

    assert_eq!(held, still_throttling);
    assert_ne!(held, Vec::<String>::new());
    assert_eq!(spent, Vec::<String>::new());
    Ok(())
}
