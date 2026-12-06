//! A Broadcast goes to every group with a live registration, one branch each, and ends as its collect policy
//! decides. What each branch did is read from what the handlers of each group recorded, and what the caller is
//! told from the `Final` frame of its stream and from `GetCall`.
//!
//! The ops of the fanout contract are called with raw frames, since the generator writes no stub for a
//! Broadcast. A notice id scripts a behaviour for each group, so that the branches of one call differ.

use std::error::Error;
use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::raw_client::{RawClient, RawStream, call_header};
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::GRACE;
use ostrel_e2e::warehouse::{Behaviour, receipt_number};
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{
    BranchResult, CallHeader, CallState as WireState, Executed as WireExecuted, Final,
    InvokeClientFrame, InvokeServerFrame, OutcomeCode as WireCode, invoke_client_frame,
};
use ostrel_testkit::fanout_contract::{Notices, pb};
use prost::Message as _;

use crate::support::{
    Test, accepted_frame, cancel_frame, cluster_serving_fanout_with, final_of, options, recorded,
    retry_policy, retrying, triple, until_groups_serve, watching_reapers,
};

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
    let client = cluster.raw_client(0).await?;
    let mut stream = client.invoke();
    let request = pb::Notice {
        notice_id: notice_id.to_owned(),
    };
    let header = CallHeader {
        timeout: Some(prost_types::Duration::try_from(timeout)?),
        type_name: "acme.fanout.v1.Notice".to_owned(),
        ..call_header(op, request.encode_to_vec())
    };
    stream
        .send(InvokeClientFrame {
            frame: Some(invoke_client_frame::Frame::Header(header)),
        })
        .await?;
    let accepted = accepted_frame(&mut stream).await?;
    Ok(RawCall {
        _client: client,
        stream,
        call_id: accepted.call_id.parse()?,
        attached: accepted.attached,
    })
}

/// The group, the code, what was executed, the detail code and the attempts of each branch, in the order of the
/// dispatch.
fn branches_of(
    branches: &[BranchResult],
) -> Result<Vec<(String, WireCode, WireExecuted, String, u32)>, Box<dyn Error>> {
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
    let cluster = cluster_serving_fanout_with(options).await?;
    let mut responders = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        responders.push(cluster.fanout_responder(index + 1, group, 2)?);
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
async fn a_broadcast_nobody_serves_ends_no_responders_with_nothing_executed() -> Test {
    let cluster = cluster_serving_fanout_with(options(2)).await?;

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
    responders[2]
        .event(
            "the first attempt of the south branch",
            &format!("started {notice}"),
            GRACE,
        )
        .await?;
    cluster.advance_clock(UNDER_THE_LOWER_BOUND).await?;
    cluster.until_reapers_passed(ExpiryKind::RetryDue).await?;
    let started_before = responders[2].count(&format!("started {notice}"));
    cluster.advance_clock(TO_THE_UPPER_BOUND).await?;
    let done = final_of(&mut call.stream).await?;

    assert_eq!(started_before, 1, "the retry waits for its backoff");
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
        [0, 1, 2].map(|index| responders[index].count(&format!("started {notice}"))),
        [1, 1, 2]
    );
    Ok(())
}

const LONGEST_CALL_ON_THE_CLOCK: Duration = crate::support::LONGEST_CALL;
