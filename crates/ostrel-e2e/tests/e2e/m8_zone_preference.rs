//! A call that prefers the registrations of zone `b` keeps that preference when it is retried and when it is
//! redelivered: the retry and the redelivery wait for a registration of the zone, and fall back to another once the
//! wait of the cluster's defaults has passed.
//!
//! One node serves `Orders/Create`, which retries on `RESPONDER_LOST` and `RESPONDER_FAILED`, and one Responder
//! of each zone serves it in the group `warehouse`, each with one credit.

use std::collections::BTreeMap;
use std::error::Error;
use std::time::Duration;

use ostrel_contract_fixtures::example_contract::{Orders, pb};
use ostrel_core::armed_waits::SESSION_CLAIM_LABEL;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::{InstancePreferenceOption, RetrySpec};
use ostrel_e2e::node_config::{CLIENT_ID, CLIENT_SECRET};
use ostrel_e2e::responder_args::ResponderArgs;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::session_fence::Dead;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, OutcomeCode as WireCode,
};
use ostrel_sdk::Completion;
use prost::Message as _;

use crate::support::{
    LONGEST_CALL, PAST_THE_FIRST_BACKOFF, Test, accepted, cluster_with, create_call, outcome_of,
    recorded, responder_binary, retry_policy, retrying, summed, triple, until_backing_off,
    until_call_watched, until_the_retry_timers_sleep,
};

const GROUP: &str = "warehouse";
const WAIT: Duration = Duration::from_secs(3);
const STEPS_TO_JUST_BEFORE_THE_WAIT: [Duration; 2] =
    [Duration::from_secs(1), Duration::from_millis(1_999)];

fn preferring_zone_b() -> ClusterOptions {
    let mut options = retrying(
        1,
        RetrySpec {
            prefer_different_responder: Some(false),
            ..retry_policy()
        },
    );
    options.extra.options.instance_preference = Some(InstancePreferenceOption {
        labels: vec![("zone".to_owned(), "b".to_owned())],
        wait: WAIT,
    });
    options
}

fn responder_of(cluster: &Cluster, zone: &str) -> Result<ResponderProcess, Box<dyn Error>> {
    let args = ResponderArgs {
        endpoint: cluster.node(0).data_endpoint(),
        client_id: CLIENT_ID.to_owned(),
        secret: CLIENT_SECRET.to_owned(),
        group: GROUP.to_owned(),
        capacity: 1,
        drain_timeout_ms: 3_000,
        shipping: false,
        broadcast: false,
        notices: false,
        feed: false,
        token_endpoint: None,
        clock_ahead_ms: 0,
        second_group: None,
        group_label_key: None,
        instance_label: Some(("zone".to_owned(), zone.to_owned())),
    };
    Ok(ResponderProcess::start(&responder_binary(), &args)?)
}

async fn until_queued(cluster: &Cluster, call_id: CallId) -> Test {
    until("the call queued", GRACE, || async {
        let status = recorded(cluster, 0, call_id).await.ok()?;
        (status.state() == WireState::Queued).then_some(())
    })
    .await?;
    Ok(())
}

/// Moves the clock to a millisecond short of the preference's wait, letting the Responders' claims run at each
/// step, and answers once the call is still queued after each of them.
async fn until_just_before_the_wait(
    cluster: &Cluster,
    call_id: CallId,
    ticks: &mut BTreeMap<String, u64>,
) -> Test {
    for step in STEPS_TO_JUST_BEFORE_THE_WAIT {
        cluster.advance_clock(step).await?;
        *ticks = cluster
            .until_every_instance_asleep_after(0, SESSION_CLAIM_LABEL, ticks)
            .await?;
        assert_eq!(
            recorded(cluster, 0, call_id).await?.state(),
            WireState::Queued,
            "the Session of zone a claimed at a tick before the wait of three seconds had passed and the call is still queued"
        );
    }
    Ok(())
}

/// A call whose first attempt zone `b`'s only Responder started and that Responder was killed, its lease lapsed: the
/// call is queued again, and a Responder of zone `a` is the one that could take it.
struct Redelivered {
    cluster: Cluster,
    zone_a: ResponderProcess,
    zone_b: ResponderProcess,
    handle: ostrel_sdk::CallHandle,
    call_id: CallId,
    order: String,
}

async fn redelivered_to_a_cluster_with_zone_a_alone() -> Result<Redelivered, Box<dyn Error>> {
    let cluster = cluster_with(preferring_zone_b()).await?;
    let mut zone_b = responder_of(&cluster, "b")?;
    zone_b.until_ready(GRACE).await?;
    let session_b = cluster.session_serving(Orders::CREATE, GROUP).await?;
    let zone_a = responder_of(&cluster, "a")?;
    zone_a.until_ready(GRACE).await?;
    let caller = cluster.client(0).await?;
    let order = Behaviour::Gate("held".to_owned()).order_id("redelivered-to-zone-b");
    let handle = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    zone_b
        .event(
            "the first attempt starting on zone b",
            &format!("started {order}"),
            GRACE,
        )
        .await?;
    until_call_watched(&cluster, 0, call_id).await?;
    let killed = cluster
        .kill_responder(&mut zone_b, None, &session_b)
        .await?;
    let call = call_id.to_string();
    cluster
        .advance_clock_past_the_lease(Orders::CREATE, 1, &[Dead::new(&killed, &call)])
        .await?;
    until_queued(&cluster, call_id).await?;
    Ok(Redelivered {
        cluster,
        zone_a,
        zone_b,
        handle,
        call_id,
        order,
    })
}

async fn ended_ok_with_attempts(
    cluster: &Cluster,
    call_id: CallId,
    attempts: u32,
) -> Result<(), Box<dyn Error>> {
    let status = recorded(cluster, 0, call_id).await?;
    let ended = outcome_of(&status)?;
    assert_eq!(triple(ended), (WireCode::Ok, WireExecuted::Yes, ""));
    assert_eq!(ended.attempts, attempts);
    Ok(())
}

/// The mutation that fails it: a redelivery clears the preference of the dispatch it redelivers, so the Responder
/// of zone `a` takes the call at once and it is never queued.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_redelivered_after_its_zone_b_responder_died_waits_for_zone_b_and_a_zone_b_responder_that_joins_takes_it()
-> Test {
    let Redelivered {
        cluster,
        zone_a,
        zone_b,
        handle,
        call_id,
        order,
    } = redelivered_to_a_cluster_with_zone_a_alone().await?;
    let mut ticks = cluster
        .until_every_instance_asleep_after(0, SESSION_CLAIM_LABEL, &BTreeMap::new())
        .await?;
    until_just_before_the_wait(&cluster, call_id, &mut ticks).await?;
    let started = format!("started {order}");
    let mut joined = responder_of(&cluster, "b")?;
    joined.until_ready(GRACE).await?;

    joined
        .event(
            "the redelivered attempt starting on zone b",
            &started,
            GRACE,
        )
        .await?;
    joined.release("held").await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    let Completion::Response(payload) = completion else {
        return Err(format!("the call was expected to answer: {completion:?}").into());
    };
    assert_eq!(
        pb::CreateOrderResponse::decode(payload.as_slice())?.order_id,
        order
    );
    ended_ok_with_attempts(&cluster, call_id, 2).await?;
    zone_b.exactly(&started, 1).await?;
    joined.exactly(&started, 1).await?;
    zone_a.exactly(&started, 0).await?;
    Ok(())
}

/// The mutation that fails it: the wait is never over for a redelivered call, so the Responder of zone `a` does
/// not take it and it ends `NO_RESPONDERS`.
#[tokio::test(flavor = "multi_thread")]
async fn a_call_redelivered_after_its_zone_b_responder_died_falls_back_to_zone_a_once_the_wait_has_passed()
-> Test {
    let Redelivered {
        cluster,
        mut zone_a,
        zone_b,
        handle,
        call_id,
        order,
    } = redelivered_to_a_cluster_with_zone_a_alone().await?;
    let mut ticks = cluster
        .until_every_instance_asleep_after(0, SESSION_CLAIM_LABEL, &BTreeMap::new())
        .await?;
    until_just_before_the_wait(&cluster, call_id, &mut ticks).await?;
    let started = format!("started {order}");

    cluster.advance_clock(cluster.poll_interval()).await?;
    zone_a
        .event(
            "the redelivered attempt starting on zone a",
            &started,
            GRACE,
        )
        .await?;
    zone_a.release("held").await?;
    let completion = bounded("the call ending", GRACE, handle.result()).await?;

    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    ended_ok_with_attempts(&cluster, call_id, 2).await?;
    zone_b.exactly(&started, 1).await?;
    zone_a.exactly(&started, 1).await?;
    Ok(())
}

/// A call that prefers zone `b` whose first attempt failed on the only Responder of zone `b`, and whose retry is
/// queued because that Responder's one credit is taken by another call, with a Responder of zone `a` serving too.
struct Retried {
    cluster: Cluster,
    zone_a: ResponderProcess,
    zone_b: ResponderProcess,
    handle: ostrel_sdk::CallHandle,
    call_id: CallId,
    occupied: ostrel_sdk::CallHandle,
    failing: String,
    ticks: BTreeMap<String, u64>,
}

async fn retried_while_zone_b_is_busy() -> Result<Retried, Box<dyn Error>> {
    let cluster = cluster_with(preferring_zone_b()).await?;
    let zone_b = responder_of(&cluster, "b")?;
    let zone_a = responder_of(&cluster, "a")?;
    zone_b.until_ready(GRACE).await?;
    zone_a.until_ready(GRACE).await?;
    let caller = cluster.client(0).await?;
    let failing = Behaviour::PanicOnFirstAttempt("boom".to_owned()).order_id("retried-in-zone-b");
    let handle = accepted(&caller, create_call(&failing, LONGEST_CALL)?).await?;
    let call_id = handle.call_id();
    zone_b
        .event(
            "the first attempt starting on zone b",
            &format!("started {failing}"),
            GRACE,
        )
        .await?;
    until_backing_off(&cluster, call_id).await?;
    let occupying = Behaviour::Gate("held".to_owned()).order_id("occupying-zone-b");
    let occupied = accepted(&caller, create_call(&occupying, LONGEST_CALL)?).await?;
    zone_b
        .event(
            "the credit of zone b taken",
            &format!("started {occupying}"),
            GRACE,
        )
        .await?;
    until_call_watched(&cluster, 0, call_id).await?;
    until_call_watched(&cluster, 0, occupied.call_id()).await?;
    until_the_retry_timers_sleep(&cluster).await?;
    let ticks = cluster
        .until_every_instance_asleep_after(0, SESSION_CLAIM_LABEL, &BTreeMap::new())
        .await?;

    cluster.advance_clock(PAST_THE_FIRST_BACKOFF).await?;
    until_queued(&cluster, call_id).await?;
    let ticks = cluster
        .until_every_instance_asleep_after(0, SESSION_CLAIM_LABEL, &ticks)
        .await?;
    Ok(Retried {
        cluster,
        zone_a,
        zone_b,
        handle,
        call_id,
        occupied,
        failing,
        ticks,
    })
}

/// The mutation that fails it: a retry dispatches without the preference of its op, so the Responder of zone `a`
/// takes the retry while the Responder of zone `b` has no credit, and the call is never queued.
#[tokio::test(flavor = "multi_thread")]
async fn a_retry_of_a_call_that_prefers_zone_b_waits_for_the_credit_of_zone_b_and_is_not_taken_by_zone_a()
-> Test {
    let Retried {
        cluster,
        zone_a,
        mut zone_b,
        handle,
        call_id,
        occupied,
        failing,
        ..
    } = retried_while_zone_b_is_busy().await?;
    let started = format!("started {failing}");
    let queued = recorded(&cluster, 0, call_id).await?.state();
    zone_b.release("held").await?;
    let occupied = bounded("the occupying call ending", GRACE, occupied.result()).await?;
    let completion = bounded("the retried call ending", GRACE, handle.result()).await?;

    assert_eq!(
        queued,
        WireState::Queued,
        "the retry waits for zone b, and the Responder of zone a had its claim tick"
    );
    assert!(matches!(occupied, Completion::Response(_)), "{occupied:?}");
    let Completion::Response(payload) = completion else {
        return Err(format!("the retry was expected to answer: {completion:?}").into());
    };
    assert_eq!(
        pb::CreateOrderResponse::decode(payload.as_slice())?.order_id,
        failing
    );
    ended_ok_with_attempts(&cluster, call_id, 2).await?;
    zone_b.exactly(&started, 2).await?;
    zone_a.exactly(&started, 0).await?;
    assert_eq!(
        summed(
            &cluster,
            "ostrel_retries_total",
            &[("outcome", "RESPONDER_FAILED")]
        )
        .await?,
        1.0
    );
    Ok(())
}

/// The mutation that fails it: the wait is never over for a retry, so the Responder of zone `a` does not take it
/// while the credit of zone `b` stays taken, and it ends `NO_RESPONDERS`.
#[tokio::test(flavor = "multi_thread")]
async fn a_retry_of_a_call_that_prefers_zone_b_falls_back_to_zone_a_once_the_wait_has_passed()
-> Test {
    let Retried {
        cluster,
        zone_a,
        mut zone_b,
        handle,
        call_id,
        occupied,
        failing,
        mut ticks,
    } = retried_while_zone_b_is_busy().await?;
    let started = format!("started {failing}");
    until_just_before_the_wait(&cluster, call_id, &mut ticks).await?;

    cluster.advance_clock(cluster.poll_interval()).await?;
    zone_a
        .event("the retried attempt starting on zone a", &started, GRACE)
        .await?;
    let completion = bounded("the retried call ending", GRACE, handle.result()).await?;
    zone_b.release("held").await?;
    let occupied = bounded("the occupying call ending", GRACE, occupied.result()).await?;

    assert!(
        matches!(completion, Completion::Response(_)),
        "{completion:?}"
    );
    assert!(matches!(occupied, Completion::Response(_)), "{occupied:?}");
    ended_ok_with_attempts(&cluster, call_id, 2).await?;
    zone_b.exactly(&started, 1).await?;
    zone_a.exactly(&started, 1).await?;
    Ok(())
}
