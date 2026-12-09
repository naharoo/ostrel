//! The quotas of an op: a call past one is `THROTTLED` and writes nothing, a `retry_after` that is honoured is
//! admitted, a concurrency slot is held by the call and not by its node, and a node that enforces a quota
//! locally holds its share of it and only that. The cluster's quotas are written in its config, on the manual
//! clock of the nodes, so that every `retry_after` is exact.
//!
//! The ops are `Orders/Move`, which no contract gives a retry or a key (the probe of `until_serving` calls
//! `Invoices/Issue`, which a quota there would starve), and `Orders/Create`, which keys its calls by `order_id`.

use std::time::Duration;

use ostrel_backend::types::SweepKind;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::{Authz, ClientSpec, ConfigOptions};
use ostrel_e2e::node_config::{CLIENT_ID, Extra, Timing};
use ostrel_e2e::node_records::node_id_of;
use ostrel_e2e::retry_wait::Wait;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::{Call, Client, Completion, Executed, OutcomeCode};

use crate::support::{
    HEARTBEAT_THAT_RENEWS, Test, Written, accepted, cluster_serving_shipping_with, cluster_with,
    failed, move_call, options, route_call, summed, written,
};

pub(crate) const MOVE: &str = "acme.orders.v1.Orders/Move";
pub(crate) const CREATE: &str = "acme.orders.v1.Orders/Create";
const OTHER_CLIENT: &str = "e2e-other";
pub(crate) const CALL_TIMEOUT: Duration = Duration::from_mins(30);
/// A rate so slow that what the real time of a scenario refills of it is nothing: a token takes this long.
const TOKEN: Duration = Duration::from_secs(1000);
pub(crate) const SLOW_RATE: f64 = 0.001;
pub(crate) const WHOLE: Duration = TOKEN;
/// How far the clock goes to leave a throttled call a hundred seconds to wait, and what is left of the token.
pub(crate) const EARLY: Duration = Duration::from_mins(15);
pub(crate) const REST: Duration = Duration::from_secs(100);
/// How far the clock goes to leave a quota's state with a minute before it could not throttle any more.
const NEARLY: Duration = Duration::from_secs(940);
/// How far the clock goes from there to pass the token, with a margin for the real time a scenario takes.
const SHORT_DEADLINE: Duration = Duration::from_secs(3);
/// How far the clock goes to leave the admission of the short call less than the least a try needs (a hundred
/// milliseconds) before its deadline: the next wait ends past the last moment a try could be answered.
const ONE_TRY_SHORT_OF_THE_DEADLINE: Duration = Duration::from_millis(2_950);
const PAST_THE_TOKEN: Duration = Duration::from_secs(120);
/// How far the clock goes to pass the lease of a node, which is a quarter of a minute, with a margin.
pub(crate) const PAST_THE_NODE_LEASE: Duration = Duration::from_secs(60);
/// The interval of a node's share of the local quota: a rate of 0.01 a second between two nodes.
const LOCAL_SHARE: Duration = Duration::from_secs(200);
fn create_call(order_id: &str, timeout: Duration) -> Result<Call, Box<dyn std::error::Error>> {
    crate::support::create_call(order_id, timeout)
}

fn dispatch_call(parcel_id: &str, timeout: Duration) -> Result<Call, Box<dyn std::error::Error>> {
    crate::support::dispatch_call(parcel_id, timeout)
}

fn quotas_section(quotas: &str) -> String {
    format!("quotas:\n{quotas}")
}

pub(crate) fn rate_quota(
    name: &str,
    op: &str,
    rate_per_second: f64,
    burst: u32,
    mode: &str,
) -> String {
    format!(
        "  - name: {name}\n    ops: [\"{op}\"]\n    kind: rate\n    key: \"client.id\"\n    \
         rate_per_second: {rate_per_second}\n    burst: {burst}\n    mode: {mode}\n"
    )
}

pub(crate) fn slots_quota(name: &str, op: &str, max_in_flight: u32) -> String {
    format!(
        "  - name: {name}\n    ops: [\"{op}\"]\n    kind: concurrency\n    key: \"client.id\"\n    \
         max_in_flight: {max_in_flight}\n"
    )
}

fn local_slots_quota(name: &str, op: &str, max_in_flight: u32) -> String {
    format!("{}    mode: local\n", slots_quota(name, op, max_in_flight))
}

pub(crate) fn quota_options(nodes: usize, quotas: &str, config: ConfigOptions) -> ClusterOptions {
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
            heartbeat_interval: HEARTBEAT_THAT_RENEWS,
            lease_ttl: Duration::from_hours(2),
            ..Timing::default()
        },
        ..options(nodes)
    }
}

fn moved(tag: &str) -> Result<Call, Box<dyn std::error::Error>> {
    move_call(&Behaviour::Answer, tag, CALL_TIMEOUT)
}

pub(crate) type Ended = (OutcomeCode, Executed, String, Wait);

/// How the call ended, a throttle's `retry_after` being read against `whole`, the wait it was spent for: it is
/// `Whole` when it falls short of `whole` by no more than the real time that has run since its cluster was ready.
pub(crate) async fn ended(
    cluster: &Cluster,
    client: &Client,
    call: Call,
    whole: Duration,
) -> Result<Ended, Box<dyn std::error::Error>> {
    let completion = bounded("the call ending", GRACE * 4, client.call(call)).await?;
    ended_as(cluster, completion, whole)
}

/// How a call that ended with `completion` ended, as [`ended`] reads it.
pub(crate) fn ended_as(
    cluster: &Cluster,
    completion: Completion,
    whole: Duration,
) -> Result<Ended, Box<dyn std::error::Error>> {
    let ran = cluster.since_ready.ran();
    Ok(match completion {
        Completion::Response(_) => ok(),
        other @ (Completion::Declared(_) | Completion::Failed(_)) => {
            let failure = failed(other)?;
            (
                failure.code(),
                failure.executed(),
                failure.detail_code().to_owned(),
                Wait::of(failure.retry_after(), whole, ran),
            )
        }
    })
}

pub(crate) fn ok() -> Ended {
    (OutcomeCode::Ok, Executed::Yes, String::new(), Wait::None)
}

pub(crate) fn throttled(wait: Wait) -> Ended {
    (OutcomeCode::Throttled, Executed::No, String::new(), wait)
}

/// What the cluster has written once its nodes have counted every call they admitted as ended. A node counts a
/// call it ended after the caller of the call was answered, so a reading taken at the answer may miss the call.
pub(crate) async fn written_with_every_call_counted(
    cluster: &Cluster,
) -> Result<Written, Box<dyn std::error::Error>> {
    let settled = until(
        "the nodes counting every admitted call as ended",
        GRACE,
        || async {
            let read = written(cluster).await.ok()?;
            (read.ended >= read.admitted).then_some(read)
        },
    )
    .await?;
    Ok(settled)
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
    let baseline = written_with_every_call_counted(&cluster).await?;

    let burst = tokio::join!(
        ended(&cluster, &first, moved("b0")?, WHOLE),
        ended(&cluster, &second, moved("b1")?, WHOLE),
        ended(&cluster, &first, moved("b2")?, WHOLE),
        ended(&cluster, &second, moved("b3")?, WHOLE),
        ended(&cluster, &first, moved("b4")?, WHOLE),
        ended(&cluster, &second, moved("b5")?, WHOLE),
        ended(&cluster, &first, moved("b6")?, WHOLE),
        ended(&cluster, &second, moved("b7")?, WHOLE),
    );
    let burst = [
        burst.0?, burst.1?, burst.2?, burst.3?, burst.4?, burst.5?, burst.6?, burst.7?,
    ];
    let admitted_after_the_burst = written_with_every_call_counted(&cluster).await?;
    let more = [
        ended(&cluster, &first, moved("later-0")?, WHOLE).await?,
        ended(&cluster, &second, moved("later-1")?, WHOLE).await?,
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
        ended(&cluster, &mine, moved("k0")?, WHOLE).await?,
        ended(&cluster, &mine, moved("k1")?, WHOLE).await?,
        ended(&cluster, &theirs, moved("k2")?, WHOLE).await?,
        ended(&cluster, &theirs, moved("k3")?, WHOLE).await?,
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
    let first = ended(&cluster, &caller, moved("h0")?, WHOLE).await?;
    let spent = ended(&cluster, &caller, moved("h1")?, WHOLE).await?;

    cluster.advance_clock_renewing(EARLY, MOVE, 1).await?;
    let before_it_is_over = ended(&cluster, &caller, moved("h2")?, REST).await?;
    cluster.advance_clock(REST).await?;
    let when_it_is_over = ended(&cluster, &caller, moved("h3")?, WHOLE).await?;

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

/// The cluster of a scenario whose calls wait a throttle out at admission as long as it takes the scenario to
/// release the slot: the retry's attempts are lifted out of reach of any real time the scenario can take.
fn quota_options_waiting_throttles_out(nodes: usize, quotas: &str) -> ClusterOptions {
    let mut options = quota_options(
        nodes,
        quotas,
        ConfigOptions {
            retry_throttled: true,
            retry_throttled_attempts: 1000,
            ..ConfigOptions::default()
        },
    );
    options
        .extra
        .sections
        .push("caps:\n  max_retry_attempts: 1000\n".to_owned());
    options
}

/// How far the clock goes to pass the wait a node takes before it asks the Backend again, which is the quota's
/// `retry_after` or the backoff of the rule, whichever is longer, with a margin: both are less than this.
const PAST_THE_NODE_WAIT: Duration = Duration::from_secs(120);

/// Waits until the nodes have asked the Backend to admit `at_least` calls since `tries_before`.
async fn until_asked(
    cluster: &Cluster,
    tries_before: f64,
    at_least: f64,
) -> Result<(), Box<dyn std::error::Error>> {
    until("the nodes asking the Backend to admit", GRACE, || async {
        let asked = admit_tries(cluster).await.ok()? - tries_before;
        (asked >= at_least).then_some(())
    })
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_policy_that_retries_throttled_waits_the_throttle_out_at_admission_and_the_call_ends_ok()
-> Test {
    let cluster = cluster_with(quota_options_waiting_throttles_out(
        1,
        &slots_quota("move-slots", MOVE, 1),
    ))
    .await?;
    let mut responder = cluster.responder(0, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let held = Behaviour::Gate("held".to_owned());
    let holding = accepted(&caller, move_call(&held, "holder", CALL_TIMEOUT)?).await?;
    responder
        .event(
            "the holder starting",
            &format!("started {}", held.order_id("holder")),
            GRACE,
        )
        .await?;
    let tries_before = admit_tries(&cluster).await?;

    let waiting_call = moved("waiter")?;
    let waiting_caller = caller.clone();
    let waiting = tokio::spawn(async move { waiting_caller.call(waiting_call).await });
    until_asked(&cluster, tries_before, 1.0).await?;
    cluster.advance_clock(PAST_THE_NODE_WAIT).await?;
    until_asked(&cluster, tries_before, 2.0).await?;
    responder.release("held").await?;
    bounded("the holder ending", GRACE, holding.result()).await?;
    cluster.advance_clock(PAST_THE_NODE_WAIT).await?;
    let waited = bounded("the waiting call ending", GRACE, waiting).await??;

    assert!(matches!(waited, Completion::Response(_)), "{waited:?}");
    assert_eq!(
        admit_tries(&cluster).await? - tries_before,
        3.0,
        "the waiting call was throttled twice, once for each time the clock passed its wait, and admitted by the third try"
    );
    for order in [
        held.order_id("holder"),
        Behaviour::Answer.order_id("waiter"),
    ] {
        responder.exactly(&format!("started {order}"), 1).await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_policy_that_retries_throttled_waits_a_rate_quota_out_by_the_clock_and_asks_the_backend_once_more()
-> Test {
    let options =
        quota_options_waiting_throttles_out(1, &rate_quota("move-rate", MOVE, 0.01, 1, "exact"));
    let cluster = cluster_with(options).await?;
    let _responder = cluster.responder(0, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let first = caller.call(moved("first")?).await;
    let tries_before = admit_tries(&cluster).await?;

    let waiting_call = moved("waiter")?;
    let waiting_caller = caller.clone();
    let waiting = tokio::spawn(async move { waiting_caller.call(waiting_call).await });
    until(
        "the node asking the Backend to admit the waiting call and being throttled",
        GRACE,
        || async {
            let asked = admit_tries(&cluster).await.ok()? - tries_before;
            (asked >= 1.0).then_some(())
        },
    )
    .await?;
    cluster.advance_clock(PAST_THE_NODE_WAIT).await?;
    let waited = bounded("the waiting call ending", GRACE, waiting).await??;

    assert!(matches!(first, Completion::Response(_)), "{first:?}");
    assert!(matches!(waited, Completion::Response(_)), "{waited:?}");
    assert_eq!(
        admit_tries(&cluster).await? - tries_before,
        2.0,
        "the waiting call asked the Backend once, was throttled, and asked once more when the clock passed its wait"
    );
    Ok(())
}

/// How many times the nodes of the cluster have asked the Backend to admit a call.
pub(crate) async fn admit_tries(cluster: &Cluster) -> Result<f64, Box<dyn std::error::Error>> {
    summed(
        cluster,
        "ostrel_backend_requests_seconds_count",
        &[("method", "admit")],
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_op_that_lists_throttled_and_allows_one_attempt_is_not_retried_at_admission() -> Test {
    let cluster = cluster_with(quota_options(
        1,
        &slots_quota("move-slots", MOVE, 1),
        ConfigOptions {
            retry_throttled: true,
            retry_throttled_attempts: 1,
            ..ConfigOptions::default()
        },
    ))
    .await?;
    let mut responder = cluster.responder(0, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let held = Behaviour::Gate("held".to_owned());
    let holding = accepted(&caller, move_call(&held, "holder", CALL_TIMEOUT)?).await?;
    responder
        .event(
            "the holder starting",
            &format!("started {}", held.order_id("holder")),
            GRACE,
        )
        .await?;
    let tries_before = admit_tries(&cluster).await?;

    let refused = ended(&cluster, &caller, moved("w1")?, WHOLE).await?;
    let tries = admit_tries(&cluster).await? - tries_before;

    assert_eq!(refused, throttled(Wait::Zero));
    assert!(
        tries.to_bits() == 1.0_f64.to_bits(),
        "the Backend was asked once: {tries} tries"
    );
    assert!(
        !a_node_waited_a_throttle_out(&cluster),
        "no node waited the throttle out"
    );
    responder.release("held").await?;
    bounded("the holder ending", GRACE, holding.result()).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_policy_that_retries_throttled_ends_the_call_throttled_by_its_deadline_while_the_slot_stays_held()
-> Test {
    let cluster = cluster_with(quota_options(
        1,
        &slots_quota("move-slots", MOVE, 1),
        ConfigOptions {
            retry_throttled: true,
            ..ConfigOptions::default()
        },
    ))
    .await?;
    let mut responder = cluster.responder(0, "warehouse", 4)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let held = Behaviour::Gate("held".to_owned());
    let holding = accepted(&caller, move_call(&held, "holder", CALL_TIMEOUT)?).await?;
    responder
        .event(
            "the holder starting",
            &format!("started {}", held.order_id("holder")),
            GRACE,
        )
        .await?;
    let baseline = written(&cluster).await?;
    let tries_before = admit_tries(&cluster).await?;

    let short = move_call(&Behaviour::Answer, "short", SHORT_DEADLINE)?;
    let short_caller = caller.clone();
    let shortened = tokio::spawn(async move { short_caller.call(short).await });
    until_asked(&cluster, tries_before, 1.0).await?;
    cluster.advance_clock(ONE_TRY_SHORT_OF_THE_DEADLINE).await?;
    let completion = bounded("the short call ending", GRACE, shortened).await??;
    let result = ended_as(&cluster, completion, WHOLE)?;
    let tries = admit_tries(&cluster).await? - tries_before;
    let after_the_throttle = written(&cluster).await?;
    responder.release("held").await?;
    bounded("the holder ending", GRACE, holding.result()).await?;
    let once_free = ended(&cluster, &caller, moved("once-free")?, WHOLE).await?;

    assert_eq!(result, throttled(Wait::Zero));
    assert_eq!(
        tries.to_bits(),
        2.0_f64.to_bits(),
        "the admission asked the Backend once, and once more when the clock reached the last moment a try could still be answered by the deadline"
    );
    assert_eq!(
        after_the_throttle, baseline,
        "the throttled call wrote nothing"
    );
    assert_eq!(once_free, ok());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_concurrency_slot_outlives_its_admitting_node_that_the_cluster_forgot_and_is_free_when_its_call_ends()
-> Test {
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
    let survivor_id =
        node_id_of(&cluster.node(1).metrics().await?).ok_or("the survivor names no id")?;
    let before = cluster.redis.node_ids().await?;

    cluster.nodes[0].kill().await?;
    cluster.advance_clock(PAST_THE_NODE_LEASE).await?;
    until("the dead node's record gone", GRACE, || async {
        let records = cluster.redis.node_ids().await.ok()?;
        (records == [survivor_id.clone()]).then_some(())
    })
    .await?;
    cluster.until_sweeps_passed(SweepKind::Nodes).await?;
    let while_held = ended(&cluster, &survivor, moved("while-held")?, WHOLE).await?;
    responder.release("held").await?;
    let call_id = handle.call_id();
    until("the call ending", GRACE, || async {
        let status = crate::support::recorded(&cluster, 1, call_id).await.ok()?;
        status.outcome.is_some().then_some(())
    })
    .await?;
    let after = ended(&cluster, &survivor, moved("after")?, WHOLE).await?;

    assert_eq!(before.len(), 2, "both nodes had a record: {before:?}");
    assert!(before.contains(&survivor_id), "{before:?}");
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
        &cluster,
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
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dedup_attach_is_not_throttled_by_a_full_local_share_where_another_call_is() -> Test {
    let cluster = cluster_with(quota_options(
        2,
        &local_slots_quota("create-slots", CREATE, 2),
        ConfigOptions::default(),
    ))
    .await?;
    let mut responder = cluster.responder(0, "warehouse", 4)?;
    let first = cluster.client(0).await?;
    cluster.until_serving(&first).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("keyed");
    let original = accepted(&first, create_call(&order, CALL_TIMEOUT)?).await?;
    responder
        .event("the call starting", &format!("started {order}"), GRACE)
        .await?;

    let duplicate = accepted(&first, create_call(&order, CALL_TIMEOUT)?).await?;
    let (original_id, duplicate_id) = (original.call_id(), duplicate.call_id());
    let other = ended(
        &cluster,
        &first,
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
    responder.exactly(&format!("started {order}"), 1).await?;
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
        &cluster,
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
        on_first.push(
            ended(
                &cluster,
                &first,
                moved(&format!("l-first-{call}"))?,
                LOCAL_SHARE,
            )
            .await?,
        );
        on_second.push(
            ended(
                &cluster,
                &second,
                moved(&format!("l-second-{call}"))?,
                LOCAL_SHARE,
            )
            .await?,
        );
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
    ended(&cluster, &caller, moved("s0")?, WHOLE).await?;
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

pub(crate) fn op_quota_options(nodes: usize) -> ClusterOptions {
    crate::support::with_tokens_out_of_reach_of_the_clock(ClusterOptions {
        extra: Extra {
            sections: Vec::new(),
            ..quota_options(nodes, "", ConfigOptions::default()).extra
        },
        ..quota_options(nodes, "", ConfigOptions::default())
    })
}

type CallOf = fn(&str, Duration) -> Result<Call, Box<dyn std::error::Error>>;

/// Holds `count` calls of `tag`-numbered parcels at the gate `held`, each started once the responder says so.
pub(crate) async fn hold_parcels(
    caller: &Client,
    responder: &ostrel_e2e::responder_process::ResponderProcess,
    tag: &str,
    count: usize,
    call_of: CallOf,
) -> Result<Vec<ostrel_sdk::CallHandle>, Box<dyn std::error::Error>> {
    let held = Behaviour::Gate("held".to_owned());
    let mut handles = Vec::new();
    for number in 0..count {
        let parcel = held.order_id(&format!("{tag}-{number}"));
        handles.push(accepted(caller, call_of(&parcel, CALL_TIMEOUT)?).await?);
        responder
            .event("the parcel starting", &format!("started {parcel}"), GRACE)
            .await?;
    }
    Ok(handles)
}

fn route_to_warehouse(parcel: &str, timeout: Duration) -> Result<Call, Box<dyn std::error::Error>> {
    Ok(route_call(parcel, timeout)?.target_group("warehouse".parse()?))
}

#[tokio::test(flavor = "multi_thread")]
async fn two_ops_with_a_quota_of_one_name_and_two_limits_are_counted_apart() -> Test {
    let cluster = cluster_serving_shipping_with(op_quota_options(1)).await?;
    let mut responder = cluster.shipping_responder(0, "warehouse", 16)?;
    let caller = cluster.client(0).await?;
    cluster.until_serving(&caller).await?;
    let mut dispatching = hold_parcels(&caller, &responder, "d", 3, dispatch_call).await?;

    let dispatch_over_its_limit = ended(
        &cluster,
        &caller,
        dispatch_call("d-over", CALL_TIMEOUT)?,
        WHOLE,
    )
    .await?;
    let mut routing = hold_parcels(&caller, &responder, "r", 5, route_to_warehouse).await?;
    let route_over_its_limit = ended(
        &cluster,
        &caller,
        route_to_warehouse("r-over", CALL_TIMEOUT)?,
        WHOLE,
    )
    .await?;
    responder.release("held").await?;
    for handle in dispatching.drain(..).chain(routing.drain(..)) {
        bounded("a held parcel ending", GRACE, handle.result()).await?;
    }
    let dispatch_after = ended(
        &cluster,
        &caller,
        dispatch_call("d-after", CALL_TIMEOUT)?,
        WHOLE,
    )
    .await?;
    let route_after = ended(
        &cluster,
        &caller,
        route_to_warehouse("r-after", CALL_TIMEOUT)?,
        WHOLE,
    )
    .await?;

    assert_eq!(dispatch_over_its_limit, throttled(Wait::Zero));
    assert_eq!(route_over_its_limit, throttled(Wait::Zero));
    assert_eq!(dispatch_after, ok());
    assert_eq!(route_after, ok());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_concurrency_quota_holds_each_node_to_its_share_and_no_more() -> Test {
    let cluster = cluster_with(quota_options(
        2,
        &local_slots_quota("move-slots", MOVE, 4),
        ConfigOptions::default(),
    ))
    .await?;
    let mut responder = cluster.responder(0, "warehouse", 8)?;
    let (first, second) = (cluster.client(0).await?, cluster.client(1).await?);
    cluster.until_serving(&first).await?;
    let held = Behaviour::Gate("held".to_owned());
    let mut holding = Vec::new();
    for (client, tag, count) in [(&first, "first", 2), (&second, "second", 2)] {
        for number in 0..count {
            let order = held.order_id(&format!("{tag}-{number}"));
            holding.push(
                accepted(
                    client,
                    move_call(&held, &format!("{tag}-{number}"), CALL_TIMEOUT)?,
                )
                .await?,
            );
            responder
                .event("the call starting", &format!("started {order}"), GRACE)
                .await?;
        }
    }

    let first_over = ended(&cluster, &first, moved("first-over")?, WHOLE).await?;
    let second_over = ended(&cluster, &second, moved("second-over")?, WHOLE).await?;
    responder.release("held").await?;
    for handle in holding {
        bounded("a held call ending", GRACE, handle.result()).await?;
    }
    let first_after = ended(&cluster, &first, moved("first-after")?, WHOLE).await?;
    let second_after = ended(&cluster, &second, moved("second-after")?, WHOLE).await?;

    assert_eq!(first_over, throttled(Wait::Zero));
    assert_eq!(second_over, throttled(Wait::Zero));
    assert_eq!(first_after, ok());
    assert_eq!(second_after, ok());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_concurrency_quota_refuses_a_nodes_third_call_while_the_cluster_limit_has_room()
-> Test {
    let cluster = cluster_with(quota_options(
        2,
        &local_slots_quota("move-slots", MOVE, 4),
        ConfigOptions::default(),
    ))
    .await?;
    let mut responder = cluster.responder(0, "warehouse", 8)?;
    let (first, second) = (cluster.client(0).await?, cluster.client(1).await?);
    cluster.until_serving(&first).await?;
    let held = Behaviour::Gate("held".to_owned());
    let mut holding = Vec::new();
    for number in 0..2 {
        let order = held.order_id(&format!("held-{number}"));
        holding.push(
            accepted(
                &first,
                move_call(&held, &format!("held-{number}"), CALL_TIMEOUT)?,
            )
            .await?,
        );
        responder
            .event("the call starting", &format!("started {order}"), GRACE)
            .await?;
    }

    let third_on_the_same_node = ended(&cluster, &first, moved("third")?, WHOLE).await?;
    let first_on_the_other_node = ended(&cluster, &second, moved("other-node")?, WHOLE).await?;
    responder.release("held").await?;
    for handle in holding {
        bounded("a held call ending", GRACE, handle.result()).await?;
    }

    assert_eq!(
        third_on_the_same_node,
        throttled(Wait::Zero),
        "the node's share is two, though two of the cluster's four are free"
    );
    assert_eq!(first_on_the_other_node, ok());
    Ok(())
}
