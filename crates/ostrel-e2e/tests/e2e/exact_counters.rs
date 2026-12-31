//! The counters of a node's metrics add up, over the nodes of a cluster, to exactly what a workload did: one
//! workload with a known number of redeliveries (a responder killed while it holds a call), retries (a handler
//! that fails its first attempt), each answer of the Dedup Record (new, attached, cached, conflict), tries a quota
//! refused and refusals. Every call has ended, and every counter is read with its labels and compared whole, so a
//! series that should not exist fails as a series that is missing does.

use std::collections::BTreeMap;
use std::error::Error;

use ostrel_backend::types::ExpiryKind;
use ostrel_contract_fixtures::example_contract::Orders;
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::metrics;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::session_fence::Dead;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_sdk::{Client, OutcomeCode};

use crate::dedup::create_call_within;
use crate::quotas::{
    MOVE, SLOW_RATE, WHOLE, ended, moved, quotas_section, rate_quota,
    written_with_every_call_counted,
};
use crate::support::{
    LONGEST_CALL, PAST_THE_FIRST_BACKOFF, Test, accepted, create_call, failed,
    past_the_avoiding_of_the_retry, retry_policy, retrying, until_backing_off, until_call_watched,
    until_the_retry_timers_sleep,
};

const CREATE: &str = "acme.orders.v1.Orders/Create";
const GROUP: &str = "warehouse";
const QUOTA: &str = "move-rate";
const REQUEST_RESPONSE: &str = "REQUEST_RESPONSE";

/// The counters of the spec table that a node of this release exposes.
const COUNTERS: [&str; 7] = [
    "ostrel_calls_total",
    "ostrel_attempts_total",
    "ostrel_redeliveries_total",
    "ostrel_retries_total",
    "ostrel_dedup_total",
    "ostrel_throttled_total",
    "ostrel_deprecated_calls_total",
];

/// A series of a counter: its name and its labels but the node's.
type Series = (String, BTreeMap<String, String>);

/// Every series of `COUNTERS` that holds a value, summed over the nodes of the cluster.
async fn counted(cluster: &Cluster) -> Result<BTreeMap<Series, f64>, Box<dyn Error>> {
    let mut counted = BTreeMap::new();
    for node in &cluster.nodes {
        for sample in metrics::parse(&node.metrics().await?) {
            if !COUNTERS.contains(&sample.name.as_str()) {
                continue;
            }
            let mut labels = sample.labels;
            labels.remove("node");
            *counted.entry((sample.name, labels)).or_insert(0.0) += sample.value;
        }
    }
    Ok(counted)
}

/// What `after` counted beyond `before`, the series that did not move left out.
fn added(before: &BTreeMap<Series, f64>, after: &BTreeMap<Series, f64>) -> BTreeMap<Series, f64> {
    after
        .iter()
        .filter_map(|(series, value)| {
            let delta = value - before.get(series).copied().unwrap_or(0.0);
            (delta != 0.0).then(|| (series.clone(), delta))
        })
        .collect()
}

fn series(name: &str, labels: &[(&str, &str)], value: f64) -> (Series, f64) {
    (
        (
            name.to_owned(),
            labels
                .iter()
                .map(|(label, text)| ((*label).to_owned(), (*text).to_owned()))
                .collect(),
        ),
        value,
    )
}

/// What the workload counts: calls and attempts by outcome, and every other counter once per thing it counts.
fn expected() -> BTreeMap<Series, f64> {
    let create = |outcome: &'static str| {
        [
            ("op", CREATE),
            ("exchange_pattern", REQUEST_RESPONSE),
            ("outcome", outcome),
        ]
    };
    let move_call = |outcome: &'static str| {
        [
            ("op", MOVE),
            ("exchange_pattern", REQUEST_RESPONSE),
            ("outcome", outcome),
        ]
    };
    let attempt = |op: &'static str, outcome: &'static str| {
        [("op", op), ("group", GROUP), ("outcome", outcome)]
    };
    let dedup = |result: &'static str| [("op", CREATE), ("result", result)];
    BTreeMap::from([
        series("ostrel_calls_total", &create("OK"), 3.0),
        series("ostrel_calls_total", &create("IDEMPOTENCY_CONFLICT"), 1.0),
        series("ostrel_calls_total", &move_call("OK"), 2.0),
        series("ostrel_calls_total", &move_call("THROTTLED"), 1.0),
        series("ostrel_attempts_total", &attempt(CREATE, "OK"), 3.0),
        series(
            "ostrel_attempts_total",
            &attempt(CREATE, "RESPONDER_FAILED"),
            1.0,
        ),
        series(
            "ostrel_attempts_total",
            &attempt(CREATE, "RESPONDER_LOST"),
            1.0,
        ),
        series("ostrel_attempts_total", &attempt(MOVE, "OK"), 2.0),
        series("ostrel_dedup_total", &dedup("new"), 3.0),
        series("ostrel_dedup_total", &dedup("attached"), 1.0),
        series("ostrel_dedup_total", &dedup("cached"), 1.0),
        series("ostrel_dedup_total", &dedup("conflict"), 1.0),
        series(
            "ostrel_throttled_total",
            &[("op", MOVE), ("quota", QUOTA)],
            1.0,
        ),
        series(
            "ostrel_retries_total",
            &[("op", CREATE), ("outcome", "RESPONDER_FAILED")],
            1.0,
        ),
        series(
            "ostrel_redeliveries_total",
            &[("op", CREATE), ("group", GROUP)],
            1.0,
        ),
    ])
}

fn total(counted: &BTreeMap<Series, f64>, name: &str) -> f64 {
    counted
        .iter()
        .filter(|((series_name, _), _)| series_name == name)
        .map(|(_, value)| value)
        .sum()
}

/// What the known workload made the nodes answer, for the scenarios that run it to check.
pub(crate) struct Answers {
    pub(crate) moves: Vec<OutcomeCode>,
    pub(crate) conflicting: OutcomeCode,
}

/// The workload whose counts [`expected`] states, on a cluster of retrying nodes with a rate quota on `Move`:
/// moves a quota throttles, a key's four dedup answers, a retried call and a call redelivered after its
/// responder was killed. Every call it makes has ended when it answers.
pub(crate) async fn run_the_known_workload(
    cluster: &Cluster,
    responder: &mut ResponderProcess,
    first: &Client,
    second: &Client,
) -> Result<Answers, Box<dyn Error>> {
    // A quota of two admits two calls and throttles the third, which writes nothing.
    let mut moves = Vec::new();
    for tag in ["m0", "m1", "m2"] {
        moves.push(ended(first, moved(tag)?, WHOLE).await?.0);
    }

    // A key's first call is new, its duplicate while it runs attaches, another request under it conflicts, and a
    // duplicate after it ended reads its cached result.
    let keyed = Behaviour::Gate("dedup".to_owned()).order_id("keyed");
    let original = accepted(first, create_call(&keyed, LONGEST_CALL)?).await?;
    responder
        .event(
            "the keyed handler starting",
            &format!("started {keyed}"),
            GRACE,
        )
        .await?;
    let attached = accepted(second, create_call(&keyed, LONGEST_CALL)?).await?;
    let conflicting = bounded(
        "the conflicting call ending",
        GRACE,
        second.call(create_call_within(&keyed, "B-2", LONGEST_CALL)?),
    )
    .await?;
    responder.release("dedup").await?;
    bounded("the original ending", GRACE, original.result()).await?;
    bounded("the attached duplicate ending", GRACE, attached.result()).await?;
    let cached = accepted(first, create_call(&keyed, LONGEST_CALL)?).await?;
    bounded("the cached duplicate ending", GRACE, cached.result()).await?;

    // A handler that fails its first attempt is retried once its backoff is over.
    let failing = Behaviour::PanicOnFirstAttempt("boom".to_owned()).order_id("failing");
    let retried = accepted(first, create_call(&failing, LONGEST_CALL)?).await?;
    until_backing_off(cluster, retried.call_id()).await?;
    until_call_watched(cluster, 0, retried.call_id()).await?;
    until_the_retry_timers_sleep(cluster).await?;
    cluster
        .advance_clock_renewing(PAST_THE_FIRST_BACKOFF, Orders::CREATE, 1)
        .await?;
    past_the_avoiding_of_the_retry(cluster, retried.call_id()).await?;
    bounded("the retried call ending", GRACE, retried.result()).await?;

    // A responder killed while it holds the call loses its lease, and the call is queued again.
    let held = Behaviour::Gate("held".to_owned()).order_id("held");
    let redelivered = accepted(first, create_call(&held, LONGEST_CALL)?).await?;
    let started = format!("started {held}");
    responder
        .event("the first attempt starting", &started, GRACE)
        .await?;
    let session = cluster.session_serving(Orders::CREATE, GROUP).await?;
    let mut standby = cluster.responder(0, GROUP, 1)?;
    standby.until_ready(GRACE).await?;
    until_call_watched(cluster, 0, redelivered.call_id()).await?;
    let killed = cluster.kill_responder(responder, None, &session).await?;
    let call = redelivered.call_id().to_string();
    cluster
        .advance_clock_past_the_lease(Orders::CREATE, 1, &[Dead::new(&killed, &call)])
        .await?;
    standby
        .event("the redelivered attempt starting", &started, GRACE)
        .await?;
    standby.release("held").await?;
    bounded("the redelivered call ending", GRACE, redelivered.result()).await?;

    Ok(Answers {
        moves,
        conflicting: failed(conflicting)?.code(),
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workload_with_known_numbers_is_counted_exactly_by_every_counter_over_the_nodes() -> Test
{
    let mut options = retrying(2, retry_policy());
    options.extra.sections = vec![quotas_section(&rate_quota(
        QUOTA, MOVE, SLOW_RATE, 2, "exact",
    ))];
    let cluster = crate::support::cluster_with(options).await?;
    let mut responder = cluster.responder(0, GROUP, 8)?;
    let (first, second) = (cluster.client(0).await?, cluster.client(1).await?);
    responder.until_ready(GRACE).await?;
    written_with_every_call_counted(&cluster).await?;
    let baseline = counted(&cluster).await?;

    let answers = run_the_known_workload(&cluster, &mut responder, &first, &second).await?;
    assert_eq!(
        answers.moves,
        [OutcomeCode::Ok, OutcomeCode::Ok, OutcomeCode::Throttled]
    );
    assert_eq!(answers.conflicting, OutcomeCode::IdempotencyConflict);
    let wanted = expected();
    until(
        "every counter of the workload reaching its count",
        GRACE,
        || async {
            let counts = added(&baseline, &counted(&cluster).await.ok()?);
            COUNTERS
                .iter()
                .all(|name| total(&counts, name) >= total(&wanted, name))
                .then_some(())
        },
    )
    .await?;
    cluster
        .until_reapers_passed(ExpiryKind::AttemptLease)
        .await?;
    cluster.until_reapers_passed(ExpiryKind::RetryDue).await?;
    assert_eq!(added(&baseline, &counted(&cluster).await?), wanted);
    Ok(())
}
