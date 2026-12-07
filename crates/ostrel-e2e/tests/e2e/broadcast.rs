//! A Broadcast goes to every group with a live registration, one branch each, and ends as its collect policy
//! decides. What each branch did is read from what the handlers of each group recorded, and what the caller is
//! told from the `Final` frame of its stream and from `GetCall`.
//!
//! The ops of the broadcast contract are called with raw frames, since the generator writes no stub for a
//! Broadcast. A notice id scripts a behaviour for each group, so that the branches of one call differ.

use std::error::Error;
use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::{ConfigOptions, RetrySpec};
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::raw_client::{RawClient, RawStream, call_header};
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::{Behaviour, receipt_number};
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{
    BranchResult, CallHeader, CallState as WireState, Executed as WireExecuted, Final,
    InvokeClientFrame, InvokeServerFrame, OutcomeCode as WireCode, invoke_client_frame,
};
use ostrel_testkit::broadcast_contract::{Notices, pb};
use prost::Message as _;

use crate::support::{
    Test, accepted_frame, cancel_frame, cluster_serving_broadcast_with, final_of, options,
    outcome_of, recorded, retry_policy, retrying, summed, triple, until_groups_serve,
    watching_reapers,
};
use crate::waiting::until_in;

const CALL_TIMEOUT: Duration = Duration::from_secs(30);

struct RawCall {
    _client: RawClient,
    stream: RawStream<InvokeClientFrame, InvokeServerFrame>,
    call_id: CallId,
    attached: bool,
}

/// Sends a Broadcast of `op` with the notice `notice_id` the way a raw caller does, and answers once the node
/// accepted it.
async fn raw_notice(
    cluster: &Cluster,
    op: &str,
    notice_id: &str,
    timeout: Duration,
) -> Result<RawCall, Box<dyn Error>> {
    let (client, mut stream) = sent_notice(cluster, op, notice_id, timeout).await?;
    let accepted = accepted_frame(&mut stream).await?;
    Ok(RawCall {
        _client: client,
        stream,
        call_id: accepted.call_id.parse()?,
        attached: accepted.attached,
    })
}

type NoticeStream = RawStream<InvokeClientFrame, InvokeServerFrame>;

/// Sends a Broadcast of `op` and answers at once, for a call that may be refused before it is accepted.
async fn sent_notice(
    cluster: &Cluster,
    op: &str,
    notice_id: &str,
    timeout: Duration,
) -> Result<(RawClient, NoticeStream), Box<dyn Error>> {
    let client = cluster.raw_client(0).await?;
    let stream = client.invoke();
    stream.send(notice_header(op, notice_id, timeout)?).await?;
    Ok((client, stream))
}

fn notice_header(
    op: &str,
    notice_id: &str,
    timeout: Duration,
) -> Result<InvokeClientFrame, Box<dyn Error>> {
    let request = pb::Notice {
        notice_id: notice_id.to_owned(),
    };
    let header = CallHeader {
        timeout: Some(prost_types::Duration::try_from(timeout)?),
        type_name: "acme.broadcast.v1.Notice".to_owned(),
        ..call_header(op, request.encode_to_vec())
    };
    Ok(InvokeClientFrame {
        frame: Some(invoke_client_frame::Frame::Header(header)),
    })
}

/// The group, the code, what was executed, the detail code and the attempts of each branch, in the order of the
/// dispatch.
fn branches_of(branches: &[BranchResult]) -> Result<Vec<Seen>, Box<dyn Error>> {
    branches
        .iter()
        .map(|branch| {
            let outcome = branch.outcome.as_ref().ok_or("a branch has no outcome")?;
            Ok((
                branch.group.clone(),
                outcome.code(),
                outcome.executed(),
                outcome.detail_code.clone(),
                outcome.attempts,
            ))
        })
        .collect()
}

fn receipt_of(branch: &BranchResult) -> Result<String, Box<dyn Error>> {
    Ok(pb::Receipt::decode(branch.payload.as_slice())?.number)
}

type Responders = Vec<ResponderProcess>;

async fn cluster_of_groups_with(
    options: ClusterOptions,
    groups: &[&str],
    op: &str,
) -> Result<(Cluster, Responders), Box<dyn Error>> {
    let cluster = cluster_serving_broadcast_with(options).await?;
    let mut responders = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        responders.push(cluster.broadcast_responder(index + 1, group, 2)?);
    }
    until_groups_serve(&cluster, op, groups).await?;
    Ok((cluster, responders))
}

async fn cluster_of_groups(
    groups: &[&str],
    op: &str,
) -> Result<(Cluster, Responders), Box<dyn Error>> {
    cluster_of_groups_with(options(groups.len() + 1), groups, op).await
}

/// Waits until the handler of every responder has started on `notice`, so that no branch is queued when the
/// scenario goes on.
async fn until_started(responders: &Responders, notice: &str) -> Result<(), Box<dyn Error>> {
    for responder in responders {
        responder
            .event("the branch starting", &format!("started {notice}"), GRACE)
            .await?;
    }
    Ok(())
}

/// What a branch is worth in an assertion: its group, code, what was executed, detail code and attempts.
type Seen = (String, WireCode, WireExecuted, String, u32);

fn seen(
    group: &str,
    code: WireCode,
    executed: WireExecuted,
    detail_code: &str,
    attempts: u32,
) -> Seen {
    (
        group.to_owned(),
        code,
        executed,
        detail_code.to_owned(),
        attempts,
    )
}

fn sorted(mut branches: Vec<Seen>) -> Vec<Seen> {
    branches.sort();
    branches
}

#[tokio::test(flavor = "multi_thread")]
async fn an_all_broadcast_whose_every_branch_answers_ends_ok_with_one_branch_per_group() -> Test {
    let (cluster, responders) =
        cluster_of_groups(&["east", "north", "south"], Notices::ANNOUNCE).await?;
    let notice = Behaviour::Answer.order_id("all-answer");

    let mut call = raw_notice(&cluster, Notices::ANNOUNCE, &notice, CALL_TIMEOUT).await?;
    let done: Final = final_of(&mut call.stream).await?;

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Ok, WireExecuted::Yes, ""),
        "{outcome:?}"
    );
    assert_eq!(outcome.attempts, 3);
    assert_eq!(
        branches_of(&done.branches)?,
        ["east", "north", "south"]
            .map(|group| (
                group.to_owned(),
                WireCode::Ok,
                WireExecuted::Yes,
                String::new(),
                1
            ))
            .to_vec()
    );
    for branch in &done.branches {
        assert_eq!(receipt_of(branch)?, receipt_number(&notice));
    }
    for responder in &responders {
        assert_eq!(responder.count(&format!("started {notice}")), 1);
    }
    let status = recorded(&cluster, 0, call.call_id).await?;
    assert_eq!(status.state(), WireState::Completed);
    assert_eq!(status.branches, done.branches);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_all_broadcast_with_a_failing_branch_ends_incomplete_and_names_every_branch() -> Test {
    let (cluster, _responders) =
        cluster_of_groups(&["east", "north", "south"], Notices::ANNOUNCE).await?;
    let notice = Behaviour::by_group(
        "all-fails",
        &[("south", &Behaviour::Panic("south-broke".to_owned()))],
    );

    let mut call = raw_notice(&cluster, Notices::ANNOUNCE, &notice, CALL_TIMEOUT).await?;
    let done = final_of(&mut call.stream).await?;

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Incomplete, WireExecuted::Yes, ""),
        "{outcome:?}"
    );
    assert_eq!(outcome.attempts, 3);
    assert_eq!(
        sorted(branches_of(&done.branches)?),
        vec![
            seen("east", WireCode::Ok, WireExecuted::Yes, "", 1),
            seen("north", WireCode::Ok, WireExecuted::Yes, "", 1),
            seen(
                "south",
                WireCode::ResponderFailed,
                WireExecuted::Unknown,
                "",
                1
            ),
        ]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_first_ok_broadcast_ends_ok_at_the_first_answer_and_cancels_the_branches_still_running()
-> Test {
    let (cluster, mut responders) =
        cluster_of_groups(&["east", "north", "south"], Notices::PROBE).await?;
    let notice = Behaviour::by_group(
        "first-ok",
        &[
            ("east", &Behaviour::Gate("east-held".to_owned())),
            ("north", &Behaviour::AfterCancelled("north-held".to_owned())),
            ("south", &Behaviour::AfterCancelled("south-held".to_owned())),
        ],
    );

    let mut call = raw_notice(&cluster, Notices::PROBE, &notice, CALL_TIMEOUT).await?;
    until_started(&responders, &notice).await?;
    responders[0].release("east-held").await?;
    let done = final_of(&mut call.stream).await?;

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Ok, WireExecuted::Yes, ""),
        "{outcome:?}"
    );
    assert_eq!(
        sorted(branches_of(&done.branches)?),
        vec![
            seen("east", WireCode::Ok, WireExecuted::Yes, "", 1),
            seen(
                "north",
                WireCode::Cancelled,
                WireExecuted::Unknown,
                "COLLECT_SATISFIED",
                1
            ),
            seen(
                "south",
                WireCode::Cancelled,
                WireExecuted::Unknown,
                "COLLECT_SATISFIED",
                1
            ),
        ]
    );
    for index in [1, 2] {
        responders[index]
            .event(
                "the cancel reaching the branch",
                &format!("cancelled {notice}"),
                GRACE,
            )
            .await?;
    }
    assert_eq!(
        recorded(&cluster, 0, call.call_id).await?.state(),
        WireState::Completed
    );
    responders[1].release("north-held").await?;
    responders[2].release("south-held").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_quorum_broadcast_ends_ok_when_two_branches_answered_and_cancels_the_third() -> Test {
    let (cluster, mut responders) =
        cluster_of_groups(&["east", "north", "south"], Notices::CONFIRM).await?;
    let notice = Behaviour::by_group(
        "quorum",
        &[
            ("east", &Behaviour::Gate("east-held".to_owned())),
            ("north", &Behaviour::Gate("north-held".to_owned())),
            ("south", &Behaviour::AfterCancelled("south-held".to_owned())),
        ],
    );

    let mut call = raw_notice(&cluster, Notices::CONFIRM, &notice, CALL_TIMEOUT).await?;
    until_started(&responders, &notice).await?;
    responders[0].release("east-held").await?;
    responders[1].release("north-held").await?;
    let done = final_of(&mut call.stream).await?;

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Ok, WireExecuted::Yes, ""),
        "{outcome:?}"
    );
    assert_eq!(
        sorted(branches_of(&done.branches)?),
        vec![
            seen("east", WireCode::Ok, WireExecuted::Yes, "", 1),
            seen("north", WireCode::Ok, WireExecuted::Yes, "", 1),
            seen(
                "south",
                WireCode::Cancelled,
                WireExecuted::Unknown,
                "COLLECT_SATISFIED",
                1
            ),
        ]
    );
    responders[2]
        .event(
            "the cancel reaching the branch",
            &format!("cancelled {notice}"),
            GRACE,
        )
        .await?;
    responders[2].release("south-held").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_quorum_that_can_no_longer_be_reached_ends_incomplete_before_the_last_branch_answers()
-> Test {
    let (cluster, mut responders) =
        cluster_of_groups(&["east", "north", "south"], Notices::CONFIRM).await?;
    let notice = Behaviour::by_group(
        "quorum-lost",
        &[
            (
                "east",
                &Behaviour::PanicAfterGate {
                    gate: "east-held".to_owned(),
                    marker: "east-broke".to_owned(),
                },
            ),
            (
                "north",
                &Behaviour::PanicAfterGate {
                    gate: "north-held".to_owned(),
                    marker: "north-broke".to_owned(),
                },
            ),
            ("south", &Behaviour::AfterCancelled("south-held".to_owned())),
        ],
    );

    let mut call = raw_notice(&cluster, Notices::CONFIRM, &notice, CALL_TIMEOUT).await?;
    until_started(&responders, &notice).await?;
    responders[0].release("east-held").await?;
    responders[1].release("north-held").await?;
    let done = final_of(&mut call.stream).await?;

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Incomplete, WireExecuted::Unknown, ""),
        "{outcome:?}"
    );
    assert_eq!(
        sorted(branches_of(&done.branches)?),
        vec![
            seen(
                "east",
                WireCode::ResponderFailed,
                WireExecuted::Unknown,
                "",
                1
            ),
            seen(
                "north",
                WireCode::ResponderFailed,
                WireExecuted::Unknown,
                "",
                1
            ),
            seen(
                "south",
                WireCode::Cancelled,
                WireExecuted::Unknown,
                "COLLECT_SATISFIED",
                1
            ),
        ]
    );
    responders[2]
        .event(
            "the cancel reaching the branch",
            &format!("cancelled {notice}"),
            GRACE,
        )
        .await?;
    responders[2].release("south-held").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_of_a_broadcast_reaches_every_branch() -> Test {
    let (cluster, mut responders) =
        cluster_of_groups(&["east", "north", "south"], Notices::ANNOUNCE).await?;
    let notice = Behaviour::AfterCancelled("held".to_owned()).order_id("cancelled");
    let mut call = raw_notice(&cluster, Notices::ANNOUNCE, &notice, CALL_TIMEOUT).await?;
    for responder in &responders {
        responder
            .event("the branch starting", &format!("started {notice}"), GRACE)
            .await?;
    }

    call.stream.send(cancel_frame("no longer wanted")).await?;
    for responder in &responders {
        responder
            .event(
                "the cancel reaching the branch",
                &format!("cancelled {notice}"),
                GRACE,
            )
            .await?;
    }
    for responder in &mut responders {
        responder.release("held").await?;
    }
    let done = final_of(&mut call.stream).await?;

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Cancelled, WireExecuted::Unknown, ""),
        "{outcome:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_of_a_broadcast_reaches_every_branch_long_before_the_next_heartbeat() -> Test {
    let groups = ["east", "north", "south"];
    let rare_heartbeats = ClusterOptions {
        timing: Timing {
            heartbeat_interval: Duration::from_mins(5),
            lease_ttl: Duration::from_mins(15),
            ..Timing::default()
        },
        ..options(groups.len() + 1)
    };
    let (cluster, mut responders) =
        cluster_of_groups_with(rare_heartbeats, &groups, Notices::ANNOUNCE).await?;
    let notice = Behaviour::AfterCancelled("held".to_owned()).order_id("cancelled-at-once");
    let mut call = raw_notice(&cluster, Notices::ANNOUNCE, &notice, CALL_TIMEOUT).await?;
    for responder in &responders {
        responder
            .event("the branch starting", &format!("started {notice}"), GRACE)
            .await?;
    }

    call.stream.send(cancel_frame("no longer wanted")).await?;

    for responder in &responders {
        responder
            .event(
                "the cancel reaching the branch",
                &format!("cancelled {notice}"),
                GRACE,
            )
            .await?;
    }
    for responder in &mut responders {
        responder.release("held").await?;
    }
    let done = final_of(&mut call.stream).await?;
    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Cancelled, WireExecuted::Unknown, ""),
        "{outcome:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broadcast_nobody_serves_ends_no_responders_with_nothing_executed() -> Test {
    let cluster = cluster_serving_broadcast_with(options(2)).await?;

    let mut call = raw_notice(&cluster, Notices::ANNOUNCE, "nobody", CALL_TIMEOUT).await?;
    let done = final_of(&mut call.stream).await?;

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::NoResponders, WireExecuted::No, ""),
        "{outcome:?}"
    );
    assert_eq!(done.branches, Vec::<BranchResult>::new());
    Ok(())
}

fn on_a_manual_clock(nodes: usize) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                op_timeout: Some(LONGEST_CALL),
                ..ConfigOptions::default()
            },
            ..Extra::default()
        },
        timing: Timing {
            lease_ttl: Duration::from_hours(3),
            ..Timing::default()
        },
        ..options(nodes)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broadcast_at_its_deadline_with_a_branch_still_running_ends_incomplete_never_deadline_exceeded()
-> Test {
    let (cluster, responders) =
        cluster_of_groups_with(on_a_manual_clock(3), &["east", "north"], Notices::ANNOUNCE).await?;
    let notice = Behaviour::by_group("deadline", &[("north", &Behaviour::Hang)]);
    let mut call = raw_notice(
        &cluster,
        Notices::ANNOUNCE,
        &notice,
        CALL_TIMEOUT_ON_THE_CLOCK,
    )
    .await?;
    until_started(&responders, &notice).await?;
    responders[0]
        .event(
            "the east branch answering",
            &format!("finished {notice}"),
            GRACE,
        )
        .await?;

    cluster
        .advance_clock(CALL_TIMEOUT_ON_THE_CLOCK + Duration::from_secs(1))
        .await?;
    let done = final_of(&mut call.stream).await?;

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Incomplete, WireExecuted::Yes, ""),
        "{outcome:?}"
    );
    assert_eq!(
        sorted(branches_of(&done.branches)?),
        vec![
            seen("east", WireCode::Ok, WireExecuted::Yes, "", 1),
            seen(
                "north",
                WireCode::DeadlineExceeded,
                WireExecuted::Unknown,
                "",
                1
            ),
        ]
    );
    Ok(())
}

/// What the manual clock allows a call and what a call of these scenarios is given.
const CALL_TIMEOUT_ON_THE_CLOCK: Duration = Duration::from_mins(20);
const LONGEST_CALL: Duration = Duration::from_mins(31);

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_of_a_running_broadcast_attaches_and_gets_the_same_final() -> Test {
    let (cluster, mut responders) =
        cluster_of_groups(&["east", "north"], Notices::REPLICATE).await?;
    let notice = Behaviour::Gate("held".to_owned()).order_id("duplicate");
    let mut original = raw_notice(&cluster, Notices::REPLICATE, &notice, CALL_TIMEOUT).await?;
    until_started(&responders, &notice).await?;

    let mut duplicate = raw_notice(&cluster, Notices::REPLICATE, &notice, CALL_TIMEOUT).await?;
    for responder in &mut responders {
        responder.release("held").await?;
    }
    let first = final_of(&mut original.stream).await?;
    let second = final_of(&mut duplicate.stream).await?;

    assert_eq!(
        (original.attached, duplicate.attached, duplicate.call_id),
        (false, true, original.call_id)
    );
    assert_eq!(first, second);
    let outcome = first.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Ok, WireExecuted::Yes, ""),
        "{outcome:?}"
    );
    for responder in &responders {
        assert_eq!(responder.count(&format!("started {notice}")), 1);
    }
    Ok(())
}

/// How far the first advance goes: half a minute under the least the first retry waits.
const UNDER_THE_LOWER_BOUND: Duration = Duration::from_secs(270);
/// How far the second advance goes, which leaves the clock at the backoff and so at the upper bound.
const TO_THE_UPPER_BOUND: Duration = Duration::from_secs(330);

#[tokio::test(flavor = "multi_thread")]
async fn a_branch_that_fails_retries_alone_and_the_other_branches_run_once() -> Test {
    let (cluster, responders) = cluster_of_groups_with(
        watching_reapers(retrying(4, retry_policy())),
        &["east", "north", "south"],
        Notices::REPLICATE,
    )
    .await?;
    let notice = Behaviour::by_group(
        "retry-alone",
        &[(
            "south",
            &Behaviour::PanicOnFirstAttempt("south-broke".to_owned()),
        )],
    );

    let mut call = raw_notice(
        &cluster,
        Notices::REPLICATE,
        &notice,
        LONGEST_CALL_ON_THE_CLOCK,
    )
    .await?;
    until_started(&responders, &notice).await?;
    cluster.advance_clock(UNDER_THE_LOWER_BOUND).await?;
    cluster.until_reapers_passed(ExpiryKind::RetryDue).await?;
    let started_before = responders[2].count(&format!("started {notice}"));
    cluster.advance_clock(TO_THE_UPPER_BOUND).await?;
    let done = bounded("the Final frame", GRACE, final_of(&mut call.stream)).await??;

    assert_eq!(started_before, 1, "the retry waits for its backoff");
    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Ok, WireExecuted::Yes, ""),
        "{done:?}"
    );
    assert_eq!(outcome.attempts, 4);
    assert_eq!(
        sorted(branches_of(&done.branches)?),
        vec![
            seen("east", WireCode::Ok, WireExecuted::Yes, "", 1),
            seen("north", WireCode::Ok, WireExecuted::Yes, "", 1),
            seen("south", WireCode::Ok, WireExecuted::Yes, "", 2),
        ]
    );
    assert_eq!(
        [0, 1, 2].map(|index| responders[index].count(&format!("started {notice}"))),
        [1, 1, 2]
    );
    Ok(())
}

const LONGEST_CALL_ON_THE_CLOCK: Duration = crate::support::LONGEST_CALL;

#[tokio::test(flavor = "multi_thread")]
async fn a_branch_whose_responder_is_killed_is_redelivered_alone_and_the_other_branches_run_once()
-> Test {
    let cluster = cluster_serving_broadcast_with(options(4)).await?;
    let east = cluster.broadcast_responder(1, "east", 2)?;
    let north = cluster.broadcast_responder(2, "north", 2)?;
    let mut lost = cluster.broadcast_responder(3, "south", 2)?;
    until_groups_serve(&cluster, Notices::REPLICATE, &["east", "north", "south"]).await?;
    let notice = Behaviour::by_group(
        "redelivered",
        &[("south", &Behaviour::Gate("south-held".to_owned()))],
    );
    let started = format!("started {notice}");

    let mut call = raw_notice(&cluster, Notices::REPLICATE, &notice, CALL_TIMEOUT).await?;
    for responder in [&east, &north, &lost] {
        responder
            .event("the branch starting", &started, GRACE)
            .await?;
    }
    let mut standby = cluster.broadcast_responder(3, "south", 2)?;
    let Timing {
        lease_ttl,
        reaper_interval,
        ..
    } = cluster.timing();
    lost.kill().await?;
    standby
        .event(
            "the redelivered branch starting",
            &started,
            lease_ttl + reaper_interval + GRACE,
        )
        .await?;
    standby.release("south-held").await?;
    let done = final_of(&mut call.stream).await?;

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Ok, WireExecuted::Yes, ""),
        "{outcome:?}"
    );
    assert_eq!(outcome.attempts, 4);
    assert_eq!(
        sorted(branches_of(&done.branches)?),
        vec![
            seen("east", WireCode::Ok, WireExecuted::Yes, "", 1),
            seen("north", WireCode::Ok, WireExecuted::Yes, "", 1),
            seen("south", WireCode::Ok, WireExecuted::Yes, "", 2),
        ]
    );
    assert_eq!(
        [
            east.count(&started),
            north.count(&started),
            lost.count(&started),
            standby.count(&started)
        ],
        [1, 1, 1, 1]
    );
    Ok(())
}

/// How long a Broadcast of these scenarios waits for a group.
const WAIT: Duration = Duration::from_mins(10);
const UNDER_THE_WAIT: Duration = Duration::from_mins(9);
const PAST_THE_WAIT: Duration = Duration::from_mins(2);

fn waiting_for_a_group(nodes: usize, recheck: Option<Duration>) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                op_timeout: Some(LONGEST_CALL),
                wait_for_responder: Some(WAIT),
                ..ConfigOptions::default()
            },
            log_level: Some("debug".to_owned()),
            ..Extra::default()
        },
        timing: Timing {
            lease_ttl: Duration::from_hours(3),
            wait_recheck_interval: recheck,
            ..Timing::default()
        },
        ..options(nodes)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broadcast_that_waits_takes_the_group_that_registers_during_the_wait_and_no_group_after_it()
-> Test {
    let cluster = cluster_serving_broadcast_with(waiting_for_a_group(3, Some(WAIT))).await?;
    let notice = Behaviour::Gate("held".to_owned()).order_id("wait-late");
    let mut call = raw_notice(&cluster, Notices::ANNOUNCE, &notice, LONGEST_CALL).await?;
    until_in(&cluster, 0, call.call_id, WireState::Waiting).await?;

    let mut east = cluster.broadcast_responder(1, "east", 2)?;
    east.event("the branch starting", &format!("started {notice}"), GRACE)
        .await?;
    let late = cluster.broadcast_responder(2, "north", 2)?;
    until_groups_serve(&cluster, Notices::ANNOUNCE, &["east", "north"]).await?;
    east.release("held").await?;
    let done = final_of(&mut call.stream).await?;

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Ok, WireExecuted::Yes, ""),
        "{outcome:?}"
    );
    assert_eq!(outcome.attempts, 1);
    assert_eq!(
        branches_of(&done.branches)?,
        vec![seen("east", WireCode::Ok, WireExecuted::Yes, "", 1)]
    );
    assert_eq!(late.count(&format!("started {notice}")), 0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broadcast_no_group_registers_for_ends_no_responders_at_the_end_of_its_wait_and_not_before()
-> Test {
    let cluster = cluster_serving_broadcast_with(waiting_for_a_group(1, None)).await?;
    let mut call = raw_notice(&cluster, Notices::ANNOUNCE, "wait-none", LONGEST_CALL).await?;
    until_in(&cluster, 0, call.call_id, WireState::Waiting).await?;

    cluster.advance_clock(UNDER_THE_WAIT).await?;
    cluster.until_reapers_passed(ExpiryKind::Wait).await?;
    let before = recorded(&cluster, 0, call.call_id).await?.state();
    cluster.advance_clock(PAST_THE_WAIT).await?;
    let done = final_of(&mut call.stream).await?;

    assert_eq!(before, WireState::Waiting);
    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::NoResponders, WireExecuted::No, ""),
        "{outcome:?}"
    );
    assert_eq!(outcome.attempts, 0);
    assert_eq!(done.branches, Vec::<BranchResult>::new());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_of_an_incomplete_broadcast_gets_the_cached_decided_result_and_runs_nothing()
-> Test {
    let (cluster, responders) =
        cluster_of_groups(&["east", "north", "south"], Notices::REPLICATE).await?;
    let notice = Behaviour::by_group(
        "dedup-incomplete",
        &[("south", &Behaviour::Panic("south-broke".to_owned()))],
    );
    let started = format!("started {notice}");
    let mut original = raw_notice(&cluster, Notices::REPLICATE, &notice, CALL_TIMEOUT).await?;
    let first = final_of(&mut original.stream).await?;
    until_in(&cluster, 0, original.call_id, WireState::Completed).await?;

    let mut duplicate = raw_notice(&cluster, Notices::REPLICATE, &notice, CALL_TIMEOUT).await?;
    let second = final_of(&mut duplicate.stream).await?;

    let outcome = first.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Incomplete, WireExecuted::Yes, ""),
        "{outcome:?}"
    );
    assert_eq!(duplicate.call_id, original.call_id);
    assert_eq!(second, first);
    assert_eq!(
        [0, 1, 2].map(|index| responders[index].count(&started)),
        [1, 1, 1]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_record_of_a_cancelled_broadcast_is_released_so_the_same_key_runs_anew() -> Test {
    let (cluster, mut responders) =
        cluster_of_groups(&["east", "north"], Notices::REPLICATE).await?;
    let notice = Behaviour::AfterCancelled("held".to_owned()).order_id("dedup-cancelled");
    let started = format!("started {notice}");
    let mut original = raw_notice(&cluster, Notices::REPLICATE, &notice, CALL_TIMEOUT).await?;
    until_started(&responders, &notice).await?;
    original
        .stream
        .send(cancel_frame("no longer wanted"))
        .await?;
    let first = final_of(&mut original.stream).await?;
    for responder in &mut responders {
        responder.release("held").await?;
    }
    until_in(&cluster, 0, original.call_id, WireState::Completed).await?;

    let mut anew = raw_notice(&cluster, Notices::REPLICATE, &notice, CALL_TIMEOUT).await?;
    for responder in &responders {
        until("the second run reaching its branch", GRACE, || async {
            (responder.count(&started) == 2).then_some(())
        })
        .await?;
    }
    anew.stream.send(cancel_frame("again")).await?;
    let second = final_of(&mut anew.stream).await?;
    for responder in &mut responders {
        responder.release("held").await?;
    }

    let outcome = first.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Cancelled, WireExecuted::Unknown, ""),
        "{outcome:?}"
    );
    assert_ne!(anew.call_id, original.call_id);
    assert!(!anew.attached);
    let again = second.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(again),
        (WireCode::Cancelled, WireExecuted::Unknown, ""),
        "{again:?}"
    );
    Ok(())
}

fn one_slot_for(op: &str, nodes: usize) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            sections: vec![format!(
                "quotas:\n  - name: notice-slots\n    ops: [\"acme.broadcast.v1.Notices/{op}\"]\n    \
                 kind: concurrency\n    key: \"client.id\"\n    max_in_flight: 1\n"
            )],
            ..Extra::default()
        },
        ..options(nodes)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broadcast_holds_one_concurrency_slot_until_its_last_branch_ended() -> Test {
    let (cluster, mut responders) = cluster_of_groups_with(
        one_slot_for("Announce", 4),
        &["east", "north", "south"],
        Notices::ANNOUNCE,
    )
    .await?;
    let holder = Behaviour::AfterCancelled("held".to_owned()).order_id("slot-holder");
    let mut first = raw_notice(&cluster, Notices::ANNOUNCE, &holder, CALL_TIMEOUT).await?;
    until_started(&responders, &holder).await?;
    first.stream.send(cancel_frame("no longer wanted")).await?;
    let decided = final_of(&mut first.stream).await?;

    let refused_id = Behaviour::Answer.order_id("slot-refused");
    let (_client, mut refused_stream) =
        sent_notice(&cluster, Notices::ANNOUNCE, &refused_id, CALL_TIMEOUT).await?;
    let refused = final_of(&mut refused_stream).await?;
    for responder in &mut responders {
        responder.release("held").await?;
    }
    until_in(&cluster, 0, first.call_id, WireState::Completed).await?;
    let freed_id = Behaviour::Answer.order_id("slot-freed");
    let mut freed = raw_notice(&cluster, Notices::ANNOUNCE, &freed_id, CALL_TIMEOUT).await?;
    let admitted = final_of(&mut freed.stream).await?;

    let decision = decided.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(decision),
        (WireCode::Cancelled, WireExecuted::Unknown, ""),
        "{decision:?}"
    );
    let throttled = refused.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(throttled),
        (WireCode::Throttled, WireExecuted::No, ""),
        "{throttled:?}"
    );
    for responder in &responders {
        assert_eq!(responder.count(&format!("started {refused_id}")), 0);
    }
    let ok = admitted.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(triple(ok), (WireCode::Ok, WireExecuted::Yes, ""), "{ok:?}");
    assert_eq!(ok.attempts, 3);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_branch_that_answers_ok_after_the_decision_changes_nothing_the_caller_reads() -> Test {
    let (cluster, mut responders) =
        cluster_of_groups(&["east", "north", "south"], Notices::PROBE).await?;
    let notice = Behaviour::by_group(
        "late-ok",
        &[
            ("east", &Behaviour::Gate("east-held".to_owned())),
            ("north", &Behaviour::AfterCancelled("north-held".to_owned())),
            ("south", &Behaviour::AfterCancelled("south-held".to_owned())),
        ],
    );
    let mut call = raw_notice(&cluster, Notices::PROBE, &notice, CALL_TIMEOUT).await?;
    until_started(&responders, &notice).await?;
    responders[0].release("east-held").await?;
    let done = final_of(&mut call.stream).await?;
    for index in [1, 2] {
        responders[index]
            .event(
                "the cancel reaching the branch",
                &format!("cancelled {notice}"),
                GRACE,
            )
            .await?;
    }

    responders[1].release("north-held").await?;
    responders[2].release("south-held").await?;
    for index in [1, 2] {
        responders[index]
            .event("the late answer", &format!("finished {notice}"), GRACE)
            .await?;
    }
    until_in(&cluster, 0, call.call_id, WireState::Completed).await?;
    let status = recorded(&cluster, 0, call.call_id).await?;

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Ok, WireExecuted::Yes, ""),
        "{outcome:?}"
    );
    assert_eq!(status.branches, done.branches);
    assert_eq!(Some(outcome_of(&status)?), done.outcome.as_ref());
    assert_eq!(
        sorted(branches_of(&status.branches)?),
        vec![
            seen("east", WireCode::Ok, WireExecuted::Yes, "", 1),
            seen(
                "north",
                WireCode::Cancelled,
                WireExecuted::Unknown,
                "COLLECT_SATISFIED",
                1
            ),
            seen(
                "south",
                WireCode::Cancelled,
                WireExecuted::Unknown,
                "COLLECT_SATISFIED",
                1
            ),
        ]
    );
    Ok(())
}

fn reminding(nodes: usize) -> ClusterOptions {
    watching_reapers(retrying(
        nodes,
        RetrySpec {
            max_attempts: 2,
            ..retry_policy()
        },
    ))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broadcast_that_found_no_group_and_backs_off_takes_the_group_registered_meanwhile_when_it_retries()
-> Test {
    let cluster = cluster_serving_broadcast_with(reminding(2)).await?;
    let notice = Behaviour::Answer.order_id("remind-late");
    let mut call = raw_notice(
        &cluster,
        Notices::REMIND,
        &notice,
        LONGEST_CALL_ON_THE_CLOCK,
    )
    .await?;
    until_in(&cluster, 0, call.call_id, WireState::Backoff).await?;
    let east = cluster.broadcast_responder(1, "east", 2)?;
    until_groups_serve(&cluster, Notices::REMIND, &["east"]).await?;

    cluster.advance_clock(UNDER_THE_LOWER_BOUND).await?;
    cluster.until_reapers_passed(ExpiryKind::RetryDue).await?;
    let before = recorded(&cluster, 0, call.call_id).await?.state();
    let started_before = east.count(&format!("started {notice}"));
    cluster.advance_clock(TO_THE_UPPER_BOUND).await?;
    let done = bounded("the Final frame", GRACE, final_of(&mut call.stream)).await??;

    assert_eq!(
        before,
        WireState::Backoff,
        "the retry waits for its backoff"
    );
    assert_eq!(started_before, 0, "no branch ran before the retry");
    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Ok, WireExecuted::Yes, ""),
        "{done:?}"
    );
    assert_eq!(outcome.attempts, 2);
    assert_eq!(
        branches_of(&done.branches)?,
        vec![seen("east", WireCode::Ok, WireExecuted::Yes, "", 2)]
    );
    assert_eq!(east.count(&format!("started {notice}")), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broadcast_that_finds_no_group_again_when_it_retries_ends_no_responders_after_its_budget()
-> Test {
    let cluster = cluster_serving_broadcast_with(reminding(2)).await?;
    let mut call = raw_notice(
        &cluster,
        Notices::REMIND,
        "remind-none",
        LONGEST_CALL_ON_THE_CLOCK,
    )
    .await?;
    until_in(&cluster, 0, call.call_id, WireState::Backoff).await?;

    cluster.advance_clock(UNDER_THE_LOWER_BOUND).await?;
    cluster.until_reapers_passed(ExpiryKind::RetryDue).await?;
    let before = recorded(&cluster, 0, call.call_id).await?.state();
    cluster.advance_clock(TO_THE_UPPER_BOUND).await?;
    let done = bounded("the Final frame", GRACE, final_of(&mut call.stream)).await??;

    assert_eq!(before, WireState::Backoff, "the budget is not spent early");
    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::NoResponders, WireExecuted::No, ""),
        "{done:?}"
    );
    assert_eq!(outcome.attempts, 0, "no attempt was dispatched");
    assert_eq!(done.branches, Vec::<BranchResult>::new());
    Ok(())
}

/// A rate of one admission every two seconds with a burst of one, which the node waits out on its own clock:
/// the manual clock moves only when a scenario says so. Two calls sent together find the burst spent by one of
/// them, whichever the node admits first.
fn throttling_alerts(nodes: usize) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                op_timeout: Some(CALL_TIMEOUT),
                retry_throttled: true,
                ..ConfigOptions::default()
            },
            sections: vec![format!(
                "quotas:\n  - name: alert-rate\n    ops: [\"{}\"]\n    kind: rate\n    key: \"client.id\"\n    \
                 rate_per_second: 0.5\n    burst: 1\n    mode: exact\n",
                Notices::ALERT
            )],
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

/// How many times the nodes of the cluster have asked the Backend to admit a call.
async fn admits(cluster: &Cluster) -> Result<f64, Box<dyn Error>> {
    summed(
        cluster,
        "ostrel_backend_requests_seconds_count",
        &[("method", "admit")],
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broadcast_throttled_at_admission_is_waited_out_and_runs_every_branch_once() -> Test {
    let (cluster, responders) =
        cluster_of_groups_with(throttling_alerts(3), &["east", "north"], Notices::ALERT).await?;
    let notices = [0, 1].map(|index| Behaviour::Answer.order_id(&format!("alert-{index}")));
    let clients = [cluster.raw_client(0).await?, cluster.raw_client(0).await?];
    let mut streams = [clients[0].invoke(), clients[1].invoke()];
    let admits_before = admits(&cluster).await?;

    for (stream, notice) in streams.iter_mut().zip(&notices) {
        stream
            .send(notice_header(Notices::ALERT, notice, CALL_TIMEOUT)?)
            .await?;
    }
    let mut finals = Vec::new();
    for stream in &mut streams {
        accepted_frame(stream).await?;
        finals.push(bounded("the Final frame", GRACE, final_of(stream)).await??);
    }

    for done in &finals {
        let outcome = done.outcome.as_ref().ok_or("no outcome")?;
        assert_eq!(
            triple(outcome),
            (WireCode::Ok, WireExecuted::Yes, ""),
            "{done:?}"
        );
        assert_eq!(
            sorted(branches_of(&done.branches)?),
            vec![
                seen("east", WireCode::Ok, WireExecuted::Yes, "", 1),
                seen("north", WireCode::Ok, WireExecuted::Yes, "", 1),
            ]
        );
    }
    assert_eq!(
        admits(&cluster).await? - admits_before,
        3.0,
        "the call that found the burst spent was throttled at admission and tried once more"
    );
    for notice in &notices {
        assert_eq!(
            [0, 1].map(|index| responders[index].count(&format!("started {notice}"))),
            [1, 1]
        );
    }
    Ok(())
}
