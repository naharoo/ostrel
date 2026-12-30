//! A Broadcast goes to every group with a live registration, one branch each, and ends as its collect policy
//! decides. What each branch did is read from what the handlers of each group recorded, and what the caller is
//! told from the `Final` frame of its stream and from `GetCall`.
//!
//! The ops of the broadcast contract are called with raw frames, since the generator writes no stub for a
//! Broadcast. A notice id scripts a behaviour for each group, so that the branches of one call differ.

use std::error::Error;
use std::pin::Pin;
use std::time::Duration;

use futures_core::Stream;

use ostrel_backend::types::ExpiryKind;
use ostrel_contract_fixtures::broadcast_contract::{Notices, pb};
use ostrel_contract_fixtures::example_contract::{
    Notices as OrdersNotices, NoticesAnnounceBranch, NoticesClient, pb as orders_pb,
};
use ostrel_core::dispatch::retry_timers::RETRY_TIMER_GRACE;
use ostrel_e2e::cluster::{Cluster, ClusterOptions};
use ostrel_e2e::config_options::{ConfigOptions, RetrySpec};
use ostrel_e2e::frame_relay::{Direction, FrameRelay, Rpc};
use ostrel_e2e::node_config::{Extra, Timing};
use ostrel_e2e::node_records::BranchRecord;
use ostrel_e2e::proxy::Proxy;
use ostrel_e2e::raw_client::{RawClient, RawStream, call_header};
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::session_fence::Dead;
use ostrel_e2e::wait::{GRACE, bounded, read_within, until};
use ostrel_e2e::warehouse::{Behaviour, notice_gate, notice_order, receipt_number};
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    BranchResult, CallHeader, CallState as WireState, Executed as WireExecuted, Final,
    InvokeClientFrame, InvokeServerFrame, OutcomeCode as WireCode, invoke_client_frame,
    invoke_server_frame,
};
use ostrel_sdk::{Attachment, Call, CallTimeout, Completion};
use prost::Message as _;

use crate::support::{
    LONG_CALL, PAST_THE_AVOIDING, Test, accepted_frame, assert_frames_are_the_branches_of,
    broadcast_final_of, cancel_frame, cluster_serving_broadcast_with, cluster_serving_contracts,
    options, outcome_of, recorded, retry_policy, retrying, summed, triple, until_attempts_ended,
    until_call_watched, until_the_retry_timers_sleep,
};
use crate::waiting::until_in;

const CALL_TIMEOUT: Duration = ostrel_e2e::wait::CALL_TIMEOUT_NO_DELAY_REACHES;

pub(crate) struct RawCall {
    _client: RawClient,
    pub(crate) stream: RawStream<InvokeClientFrame, InvokeServerFrame>,
    pub(crate) call_id: CallId,
    pub(crate) attached: bool,
}

/// Sends a Broadcast of `op` with the notice `notice_id` the way a raw caller does, and answers once the node
/// accepted it.
pub(crate) async fn raw_notice(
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

pub(crate) fn notice_header(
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
pub(crate) fn branches_of(branches: &[BranchResult]) -> Result<Vec<Seen>, Box<dyn Error>> {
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

pub(crate) type Responders = Vec<ResponderProcess>;

pub(crate) async fn cluster_of_groups_with(
    options: ClusterOptions,
    groups: &[&str],
) -> Result<(Cluster, Responders), Box<dyn Error>> {
    let cluster = cluster_serving_broadcast_with(options).await?;
    let mut responders = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        responders.push(cluster.broadcast_responder(index + 1, group, 2)?);
    }
    for responder in &responders {
        responder.until_ready(GRACE).await?;
    }
    Ok((cluster, responders))
}

pub(crate) async fn cluster_of_groups(
    groups: &[&str],
) -> Result<(Cluster, Responders), Box<dyn Error>> {
    cluster_of_groups_with(options(groups.len() + 1), groups).await
}

/// Waits until the handler of every responder has started on `notice`, so that no branch is queued when the
/// scenario goes on.
pub(crate) async fn until_started(
    responders: &Responders,
    notice: &str,
) -> Result<(), Box<dyn Error>> {
    for responder in responders {
        responder
            .event("the branch starting", &format!("started {notice}"), GRACE)
            .await?;
    }
    Ok(())
}

/// What a branch is worth in an assertion: its group, code, what was executed, detail code and attempts.
pub(crate) type Seen = (String, WireCode, WireExecuted, String, u32);

pub(crate) fn seen(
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

pub(crate) fn sorted(mut branches: Vec<Seen>) -> Vec<Seen> {
    branches.sort();
    branches
}

#[tokio::test(flavor = "multi_thread")]
async fn an_all_broadcast_whose_every_branch_answers_ends_ok_with_one_branch_per_group() -> Test {
    let (cluster, responders) = cluster_of_groups(&["east", "north", "south"]).await?;
    let notice = Behaviour::Answer.order_id("all-answer");

    let mut call = raw_notice(&cluster, Notices::ANNOUNCE, &notice, CALL_TIMEOUT).await?;
    let done: Final = broadcast_final_of(&mut call.stream).await?;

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
        responder.exactly(&format!("started {notice}"), 1).await?;
    }
    let status = recorded(&cluster, 0, call.call_id).await?;
    assert_eq!(status.state(), WireState::Completed);
    assert_eq!(status.branches, done.branches);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn an_all_broadcast_with_a_failing_branch_ends_incomplete_and_names_every_branch() -> Test {
    let (cluster, _responders) = cluster_of_groups(&["east", "north", "south"]).await?;
    let notice = Behaviour::by_group(
        "all-fails",
        &[("south", &Behaviour::Panic("south-broke".to_owned()))],
    );

    let mut call = raw_notice(&cluster, Notices::ANNOUNCE, &notice, CALL_TIMEOUT).await?;
    let done = broadcast_final_of(&mut call.stream).await?;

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
    let (cluster, mut responders) = cluster_of_groups(&["east", "north", "south"]).await?;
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
    let done = broadcast_final_of(&mut call.stream).await?;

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
    let (cluster, mut responders) = cluster_of_groups(&["east", "north", "south"]).await?;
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
    let done = broadcast_final_of(&mut call.stream).await?;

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
    let (cluster, mut responders) = cluster_of_groups(&["east", "north", "south"]).await?;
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
    let done = broadcast_final_of(&mut call.stream).await?;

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
    let (cluster, mut responders) = cluster_of_groups(&["east", "north", "south"]).await?;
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
    let done = broadcast_final_of(&mut call.stream).await?;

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
    let (cluster, mut responders) = cluster_of_groups_with(rare_heartbeats, &groups).await?;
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
    let done = broadcast_final_of(&mut call.stream).await?;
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
    let done = broadcast_final_of(&mut call.stream).await?;

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::NoResponders, WireExecuted::No, ""),
        "{outcome:?}"
    );
    assert_eq!(done.branches, Vec::<BranchResult>::new());
    Ok(())
}

pub(crate) fn on_a_manual_clock(nodes: usize) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                manual_clock: true,
                op_timeout: Some(LONGEST_CALL),
                token_ttl: Some(crate::support::TOKENS_OUT_OF_REACH_OF_THE_CLOCK),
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
        cluster_of_groups_with(on_a_manual_clock(3), &["east", "north"]).await?;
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

    until_call_watched(&cluster, 0, call.call_id).await?;
    cluster
        .advance_clock(CALL_TIMEOUT_ON_THE_CLOCK + Duration::from_secs(1))
        .await?;
    let done = broadcast_final_of(&mut call.stream).await?;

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
pub(crate) const CALL_TIMEOUT_ON_THE_CLOCK: Duration = Duration::from_mins(20);
const LONGEST_CALL: Duration = Duration::from_mins(31);

#[tokio::test(flavor = "multi_thread")]
async fn a_duplicate_of_a_running_broadcast_attaches_and_gets_the_same_final() -> Test {
    let (cluster, mut responders) = cluster_of_groups(&["east", "north"]).await?;
    let notice = Behaviour::Gate("held".to_owned()).order_id("duplicate");
    let mut original = raw_notice(&cluster, Notices::REPLICATE, &notice, CALL_TIMEOUT).await?;
    until_started(&responders, &notice).await?;

    let mut duplicate = raw_notice(&cluster, Notices::REPLICATE, &notice, CALL_TIMEOUT).await?;
    for responder in &mut responders {
        responder.release("held").await?;
    }
    let first = broadcast_final_of(&mut original.stream).await?;
    let second = broadcast_final_of(&mut duplicate.stream).await?;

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
        responder.exactly(&format!("started {notice}"), 1).await?;
    }
    Ok(())
}

/// The record of the branch of `group` of `call_id` in the Redis of the cluster.
pub(crate) async fn branch_record(
    cluster: &Cluster,
    call_id: CallId,
    group: &str,
) -> Result<Option<BranchRecord>, Box<dyn Error>> {
    Ok(cluster
        .redis
        .branch_record(&call_id.to_string(), group)
        .await?)
}

/// What the Backend records of a branch whose first attempt failed and whose retry is not yet due.
fn backing_off_after_one_attempt() -> BranchRecord {
    BranchRecord {
        state: "BACKOFF".to_owned(),
        attempts: 1,
    }
}

/// Waits until the retry of the branch of `group` is queued, which it is only once its backoff has passed and the
/// Session that failed is the only one of its group, and then moves the clock past the second the Backend keeps
/// that Session from it.
async fn past_the_avoiding_of_the_retry_of(
    cluster: &Cluster,
    call_id: CallId,
    group: &str,
) -> Result<(), Box<dyn Error>> {
    until("the retry of the branch queued", GRACE, || async {
        let record = branch_record(cluster, call_id, group).await.ok()??;
        (record.state == "QUEUED").then_some(())
    })
    .await?;
    cluster.advance_clock(PAST_THE_AVOIDING).await?;
    Ok(())
}

/// How far the first advance goes: half a minute under the least the first retry waits.
const UNDER_THE_LOWER_BOUND: Duration = Duration::from_secs(270);
/// How far the second advance goes: to the backoff, which is the upper bound, and past the grace its retry timer
/// waits after it.
const PAST_THE_UPPER_BOUND: Duration = Duration::from_secs(330).saturating_add(RETRY_TIMER_GRACE);

#[tokio::test(flavor = "multi_thread")]
async fn a_branch_that_fails_retries_alone_and_the_other_branches_run_once() -> Test {
    let (cluster, responders) =
        cluster_of_groups_with(retrying(4, retry_policy()), &["east", "north", "south"]).await?;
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
    until_attempts_ended(&cluster, "RESPONDER_FAILED", 1.0).await?;
    until_call_watched(&cluster, 0, call.call_id).await?;
    cluster.advance_clock(UNDER_THE_LOWER_BOUND).await?;
    cluster.until_reapers_passed(ExpiryKind::RetryDue).await?;
    let south_before = branch_record(&cluster, call.call_id, "south").await?;
    until_the_retry_timers_sleep(&cluster).await?;
    cluster.advance_clock(PAST_THE_UPPER_BOUND).await?;
    past_the_avoiding_of_the_retry_of(&cluster, call.call_id, "south").await?;
    let done = bounded(
        "the Final frame",
        GRACE,
        broadcast_final_of(&mut call.stream),
    )
    .await??;

    assert_eq!(
        south_before,
        Some(backing_off_after_one_attempt()),
        "the retry waits for its backoff"
    );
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
    for (index, times) in [(0, 1), (1, 1), (2, 2)] {
        responders[index]
            .exactly(&format!("started {notice}"), times)
            .await?;
    }
    Ok(())
}

const LONGEST_CALL_ON_THE_CLOCK: Duration = crate::support::LONGEST_CALL;

#[tokio::test(flavor = "multi_thread")]
async fn a_branch_whose_responder_is_killed_is_redelivered_alone_and_the_other_branches_run_once()
-> Test {
    let cluster = cluster_serving_broadcast_with(
        crate::support::with_tokens_out_of_reach_of_the_clock(crate::support::on_a_manual_clock(4)),
    )
    .await?;
    let east = cluster.broadcast_responder(1, "east", 2)?;
    let north = cluster.broadcast_responder(2, "north", 2)?;
    let mut lost = cluster.broadcast_responder(3, "south", 2)?;
    for responder in [&east, &north, &lost] {
        responder.until_ready(GRACE).await?;
    }
    let notice = Behaviour::by_group(
        "redelivered",
        &[("south", &Behaviour::Gate("south-held".to_owned()))],
    );
    let started = format!("started {notice}");

    let mut call = raw_notice(
        &cluster,
        Notices::REPLICATE,
        &notice,
        LONGEST_CALL_ON_THE_CLOCK,
    )
    .await?;
    for responder in [&east, &north, &lost] {
        responder
            .event("the branch starting", &started, GRACE)
            .await?;
    }
    let session = cluster.session_serving(Notices::REPLICATE, "south").await?;
    let mut standby = cluster.broadcast_responder(3, "south", 2)?;
    standby.until_ready(GRACE).await?;
    for group in ["east", "north"] {
        until("a surviving branch ended", GRACE, || async {
            let record = branch_record(&cluster, call.call_id, group).await.ok()??;
            (record.state == "COMPLETED").then_some(())
        })
        .await?;
    }
    let killed = cluster.kill_responder(&mut lost, None, &session).await?;
    let called = call.call_id.to_string();
    until_call_watched(&cluster, 0, call.call_id).await?;
    cluster
        .advance_clock_past_the_lease(Notices::REPLICATE, 3, &[Dead::new(&killed, &called)])
        .await?;
    standby
        .event("the redelivered branch starting", &started, GRACE)
        .await?;
    standby.release("south-held").await?;
    let done = broadcast_final_of(&mut call.stream).await?;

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
    for responder in [&east, &north, &lost, &standby] {
        responder.exactly(&started, 1).await?;
    }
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
    late.until_ready(GRACE).await?;
    east.release("held").await?;
    let done = broadcast_final_of(&mut call.stream).await?;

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
    late.exactly(&format!("started {notice}"), 0).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broadcast_no_group_registers_for_ends_no_responders_at_the_end_of_its_wait_and_not_before()
-> Test {
    let cluster = cluster_serving_broadcast_with(waiting_for_a_group(1, None)).await?;
    let mut call = raw_notice(&cluster, Notices::ANNOUNCE, "wait-none", LONGEST_CALL).await?;
    until_in(&cluster, 0, call.call_id, WireState::Waiting).await?;

    until_call_watched(&cluster, 0, call.call_id).await?;
    cluster.advance_clock(UNDER_THE_WAIT).await?;
    cluster.until_reapers_passed(ExpiryKind::Wait).await?;
    let before = recorded(&cluster, 0, call.call_id).await?.state();
    cluster.advance_clock(PAST_THE_WAIT).await?;
    let done = broadcast_final_of(&mut call.stream).await?;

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
    let (cluster, responders) = cluster_of_groups(&["east", "north", "south"]).await?;
    let notice = Behaviour::by_group(
        "dedup-incomplete",
        &[("south", &Behaviour::Panic("south-broke".to_owned()))],
    );
    let started = format!("started {notice}");
    let mut original = raw_notice(&cluster, Notices::REPLICATE, &notice, CALL_TIMEOUT).await?;
    let first = broadcast_final_of(&mut original.stream).await?;
    until_in(&cluster, 0, original.call_id, WireState::Completed).await?;

    let mut duplicate = raw_notice(&cluster, Notices::REPLICATE, &notice, CALL_TIMEOUT).await?;
    let second = broadcast_final_of(&mut duplicate.stream).await?;

    let outcome = first.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Incomplete, WireExecuted::Yes, ""),
        "{outcome:?}"
    );
    assert_eq!(duplicate.call_id, original.call_id);
    assert_eq!(second, first);
    for responder in &responders {
        responder.exactly(&started, 1).await?;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_record_of_a_cancelled_broadcast_is_released_so_the_same_key_runs_anew() -> Test {
    let (cluster, mut responders) = cluster_of_groups(&["east", "north"]).await?;
    let notice = Behaviour::AfterCancelled("held".to_owned()).order_id("dedup-cancelled");
    let started = format!("started {notice}");
    let mut original = raw_notice(&cluster, Notices::REPLICATE, &notice, CALL_TIMEOUT).await?;
    until_started(&responders, &notice).await?;
    original
        .stream
        .send(cancel_frame("no longer wanted"))
        .await?;
    let first = broadcast_final_of(&mut original.stream).await?;
    for responder in &mut responders {
        responder.release("held").await?;
    }
    until_in(&cluster, 0, original.call_id, WireState::Completed).await?;

    let mut anew = raw_notice(&cluster, Notices::REPLICATE, &notice, CALL_TIMEOUT).await?;
    for responder in &responders {
        responder.until_count(&started, 2, GRACE).await?;
    }
    anew.stream.send(cancel_frame("again")).await?;
    let second = broadcast_final_of(&mut anew.stream).await?;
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
    let (cluster, mut responders) =
        cluster_of_groups_with(one_slot_for("Announce", 4), &["east", "north", "south"]).await?;
    let holder = Behaviour::AfterCancelled("held".to_owned()).order_id("slot-holder");
    let mut first = raw_notice(&cluster, Notices::ANNOUNCE, &holder, CALL_TIMEOUT).await?;
    until_started(&responders, &holder).await?;
    first.stream.send(cancel_frame("no longer wanted")).await?;
    let decided = broadcast_final_of(&mut first.stream).await?;

    let refused_id = Behaviour::Answer.order_id("slot-refused");
    let (_client, mut refused_stream) =
        sent_notice(&cluster, Notices::ANNOUNCE, &refused_id, CALL_TIMEOUT).await?;
    let refused = broadcast_final_of(&mut refused_stream).await?;
    for responder in &mut responders {
        responder.release("held").await?;
    }
    until_in(&cluster, 0, first.call_id, WireState::Completed).await?;
    let freed_id = Behaviour::Answer.order_id("slot-freed");
    let mut freed = raw_notice(&cluster, Notices::ANNOUNCE, &freed_id, CALL_TIMEOUT).await?;
    let admitted = broadcast_final_of(&mut freed.stream).await?;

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
        responder
            .exactly(&format!("started {refused_id}"), 0)
            .await?;
    }
    let ok = admitted.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(triple(ok), (WireCode::Ok, WireExecuted::Yes, ""), "{ok:?}");
    assert_eq!(ok.attempts, 3);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_branch_that_answers_ok_after_the_decision_changes_nothing_the_caller_reads() -> Test {
    let (cluster, mut responders) = cluster_of_groups(&["east", "north", "south"]).await?;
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
    let done = broadcast_final_of(&mut call.stream).await?;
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
    retrying(
        nodes,
        RetrySpec {
            max_attempts: 2,
            ..retry_policy()
        },
    )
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
    east.until_ready(GRACE).await?;
    let mut served_first = raw_notice(
        &cluster,
        Notices::REMIND,
        &Behaviour::Answer.order_id("remind-served-first"),
        LONGEST_CALL_ON_THE_CLOCK,
    )
    .await?;
    bounded(
        "the serving Broadcast ending",
        GRACE,
        broadcast_final_of(&mut served_first.stream),
    )
    .await??;

    until_call_watched(&cluster, 0, call.call_id).await?;
    cluster.advance_clock(UNDER_THE_LOWER_BOUND).await?;
    cluster.until_reapers_passed(ExpiryKind::RetryDue).await?;
    let before = recorded(&cluster, 0, call.call_id).await?.state();
    let started_before = east.settled_count(&format!("started {notice}")).await?;
    until_the_retry_timers_sleep(&cluster).await?;
    cluster.advance_clock(PAST_THE_UPPER_BOUND).await?;
    let done = bounded(
        "the Final frame",
        GRACE,
        broadcast_final_of(&mut call.stream),
    )
    .await??;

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
    east.exactly(&format!("started {notice}"), 1).await?;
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

    until_call_watched(&cluster, 0, call.call_id).await?;
    cluster.advance_clock(UNDER_THE_LOWER_BOUND).await?;
    cluster.until_reapers_passed(ExpiryKind::RetryDue).await?;
    let before = recorded(&cluster, 0, call.call_id).await?.state();
    until_the_retry_timers_sleep(&cluster).await?;
    cluster.advance_clock(PAST_THE_UPPER_BOUND).await?;
    let done = bounded(
        "the Final frame",
        GRACE,
        broadcast_final_of(&mut call.stream),
    )
    .await??;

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

/// One concurrency slot for the op, with the throttle waited out at admission as often as a scenario can take
/// to release it: the slot is held by a call the scenario gates, so a call that finds it taken is throttled
/// whatever the speed of the machine.
fn throttling_alerts(nodes: usize) -> ClusterOptions {
    ClusterOptions {
        extra: Extra {
            options: ConfigOptions {
                op_timeout: Some(CALL_TIMEOUT),
                retry_throttled: true,
                retry_throttled_attempts: 1000,
                ..ConfigOptions::default()
            },
            sections: vec![
                "caps:\n  max_retry_attempts: 1000\n".to_owned(),
                format!(
                    "quotas:\n  - name: alert-slots\n    ops: [\"{}\"]\n    kind: concurrency\n    \
                 key: \"client.id\"\n    max_in_flight: 1\n",
                    Notices::ALERT
                ),
            ],
            ..Extra::default()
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
    let (cluster, mut responders) =
        cluster_of_groups_with(throttling_alerts(3), &["east", "north"]).await?;
    let held = Behaviour::Gate("held".to_owned());
    let holder = held.order_id("holder");
    let waiter = Behaviour::Answer.order_id("waiter");
    let mut holding = raw_notice(&cluster, Notices::ALERT, &holder, CALL_TIMEOUT).await?;
    until_started(&responders, &holder).await?;
    let admits_before = admits(&cluster).await?;

    let (_client, mut waiting) =
        sent_notice(&cluster, Notices::ALERT, &waiter, CALL_TIMEOUT).await?;
    until(
        "the node asking the Backend to admit the waiting call twice",
        GRACE,
        || async {
            let asked = admits(&cluster).await.ok()? - admits_before;
            (asked >= 2.0).then_some(())
        },
    )
    .await?;
    for responder in &mut responders {
        responder.release("held").await?;
    }
    accepted_frame(&mut waiting).await?;
    let second_final =
        bounded("the Final frame", GRACE, broadcast_final_of(&mut waiting)).await??;
    let held_final = bounded(
        "the Final frame of the holder",
        GRACE,
        broadcast_final_of(&mut holding.stream),
    )
    .await??;

    for done in [&held_final, &second_final] {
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
    for notice in [&holder, &waiter] {
        for responder in &responders {
            responder.exactly(&format!("started {notice}"), 1).await?;
        }
    }
    Ok(())
}

/// The next frame of the stream that is not a keepalive.
async fn next_content<Out>(
    stream: &mut RawStream<Out, InvokeServerFrame>,
) -> Result<invoke_server_frame::Frame, Box<dyn Error>> {
    read_within::<_, Box<dyn Error>>("a frame that is not a keepalive", GRACE, async {
        loop {
            match stream
                .next(GRACE)
                .await?
                .and_then(|frame| frame.frame)
                .ok_or("the stream ended")?
            {
                invoke_server_frame::Frame::Keepalive(_) => {}
                frame @ (invoke_server_frame::Frame::Accepted(_)
                | invoke_server_frame::Frame::Item(_)
                | invoke_server_frame::Frame::Credits(_)
                | invoke_server_frame::Frame::Progress(_)
                | invoke_server_frame::Frame::Branch(_)
                | invoke_server_frame::Frame::Final(_)
                | invoke_server_frame::Frame::Moved(_)) => return Ok(frame),
            }
        }
    })
    .await
}

/// The next frame, which must be a `branch`.
async fn next_branch<Out>(
    stream: &mut RawStream<Out, InvokeServerFrame>,
) -> Result<BranchResult, Box<dyn Error>> {
    match next_content(stream).await? {
        invoke_server_frame::Frame::Branch(branch) => Ok(branch),
        other @ (invoke_server_frame::Frame::Accepted(_)
        | invoke_server_frame::Frame::Item(_)
        | invoke_server_frame::Frame::Credits(_)
        | invoke_server_frame::Frame::Progress(_)
        | invoke_server_frame::Frame::Final(_)
        | invoke_server_frame::Frame::Moved(_)
        | invoke_server_frame::Frame::Keepalive(_)) => {
            Err(format!("the stream answered {other:?} where a branch was due").into())
        }
    }
}

/// Every frame up to the `Final` one, keepalives left out, and what follows the `Final`: nothing.
async fn frames_to_the_end<Out>(
    stream: &mut RawStream<Out, InvokeServerFrame>,
) -> Result<Vec<invoke_server_frame::Frame>, Box<dyn Error>> {
    let frames = stream
        .collect_until(GRACE, |frame| {
            matches!(frame.frame, Some(invoke_server_frame::Frame::Final(_)))
        })
        .await?;
    assert!(
        stream.next(GRACE).await?.is_none(),
        "nothing follows the Final frame"
    );
    Ok(frames
        .into_iter()
        .filter_map(|frame| frame.frame)
        .filter(|frame| !matches!(frame, invoke_server_frame::Frame::Keepalive(_)))
        .collect())
}

/// The branch a `branch` frame carries.
fn branch_of(frame: Option<&invoke_server_frame::Frame>) -> Result<BranchResult, Box<dyn Error>> {
    match frame {
        Some(invoke_server_frame::Frame::Branch(branch)) => Ok(branch.clone()),
        other => Err(format!("a branch frame was due, got {other:?}").into()),
    }
}

fn the_final(frame: Option<&invoke_server_frame::Frame>) -> Result<&Final, Box<dyn Error>> {
    match frame {
        Some(invoke_server_frame::Frame::Final(done)) => Ok(done),
        other => Err(format!("a Final frame was due, got {other:?}").into()),
    }
}

/// `east` answers at once; `north` and `south` are held until the scenario releases them.
fn two_held(tag: &str) -> String {
    Behaviour::by_group(
        tag,
        &[
            ("north", &Behaviour::Gate("north-held".to_owned())),
            ("south", &Behaviour::Gate("south-held".to_owned())),
        ],
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_of_a_broadcast_is_sent_a_branch_frame_as_each_branch_ends_before_the_one_that_ends_it()
-> Test {
    let (cluster, mut responders) = cluster_of_groups(&["east", "north", "south"]).await?;
    let notice = two_held("branch-frames");

    let mut call = raw_notice(&cluster, Notices::ANNOUNCE, &notice, CALL_TIMEOUT).await?;
    let east = next_branch(&mut call.stream).await?;
    responders[1].release("north-held").await?;
    let north = next_branch(&mut call.stream).await?;
    responders[2].release("south-held").await?;
    let rest = frames_to_the_end(&mut call.stream).await?;
    let south = branch_of(rest.first())?;

    assert_eq!(
        branches_of(std::slice::from_ref(&east))?,
        vec![seen("east", WireCode::Ok, WireExecuted::Yes, "", 1)],
        "the first branch to end, while the other two are held"
    );
    assert_eq!(receipt_of(&east)?, receipt_number(&notice));
    assert_eq!(
        branches_of(std::slice::from_ref(&north))?,
        vec![seen("north", WireCode::Ok, WireExecuted::Yes, "", 1)],
        "the second, while the last is held"
    );
    assert_eq!(receipt_of(&north)?, receipt_number(&notice));
    assert_eq!(
        branches_of(std::slice::from_ref(&south))?,
        vec![seen("south", WireCode::Ok, WireExecuted::Yes, "", 1)],
        "the branch whose end completes the call is sent as a frame too, just before the Final frame"
    );
    assert_eq!(rest.len(), 2, "its frame, then the Final frame: {rest:?}");
    let done = the_final(rest.get(1))?;
    assert_eq!(
        sorted(branches_of(&done.branches)?),
        vec![
            seen("east", WireCode::Ok, WireExecuted::Yes, "", 1),
            seen("north", WireCode::Ok, WireExecuted::Yes, "", 1),
            seen("south", WireCode::Ok, WireExecuted::Yes, "", 1),
        ],
        "the Final frame carries every branch"
    );
    assert_frames_are_the_branches_of(&[east, north, south], done)?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_attached_to_a_broadcast_in_flight_is_sent_the_branch_that_ended_and_then_the_rest()
-> Test {
    let (cluster, mut responders) = cluster_of_groups(&["east", "north", "south"]).await?;
    let notice = two_held("branch-frames-attached");
    let mut call = raw_notice(&cluster, Notices::ANNOUNCE, &notice, CALL_TIMEOUT).await?;
    let east = next_branch(&mut call.stream).await?;

    let latecomer = cluster.raw_client(1).await?;
    let mut attaching = latecomer.attach();
    attaching
        .send(crate::support::attach_header_frame(call.call_id))
        .await?;
    crate::support::accepted_call_id(&mut attaching).await?;
    let joined_east = next_branch(&mut attaching).await?;
    responders[1].release("north-held").await?;
    let joined_north = next_branch(&mut attaching).await?;
    responders[2].release("south-held").await?;
    let rest = frames_to_the_end(&mut attaching).await?;
    let joined_south = branch_of(rest.first())?;

    assert_eq!(
        joined_east, east,
        "the branch that ended before the attach comes first"
    );
    assert_eq!(joined_north.group, "north");
    assert_eq!(
        joined_south.group, "south",
        "the last branch's frame precedes the Final"
    );
    assert_eq!(rest.len(), 2, "its frame, then the Final frame: {rest:?}");
    let done = the_final(rest.get(1))?;
    assert_eq!(
        done.branches.len(),
        3,
        "the Final frame still carries every branch"
    );
    assert_frames_are_the_branches_of(&[joined_east, joined_north, joined_south], done)?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_does_not_list_broadcast_is_sent_the_final_frame_alone_with_every_branch()
-> Test {
    let (cluster, mut responders) = cluster_of_groups(&["east", "north"]).await?;
    let notice = Behaviour::by_group(
        "branch-frames-declined",
        &[("north", &Behaviour::Gate("north-held".to_owned()))],
    );
    let plain = cluster.raw_client(0).await?;
    let mut declining = plain.invoke_listing("attach,moved");
    declining
        .send(notice_header(Notices::ANNOUNCE, &notice, CALL_TIMEOUT)?)
        .await?;
    let accepted = accepted_frame(&mut declining).await?;

    let second_node = cluster.raw_client(1).await?;
    let mut observing = second_node.attach();
    observing
        .send(crate::support::attach_header_frame(
            accepted.call_id.parse()?,
        ))
        .await?;
    crate::support::accepted_call_id(&mut observing).await?;
    let seen_by_observer = next_branch(&mut observing).await?;
    responders[1].release("north-held").await?;
    let frames = frames_to_the_end(&mut declining).await?;

    assert_eq!(
        seen_by_observer.group, "east",
        "the branch had ended, and a caller that lists broadcast was sent it"
    );
    assert_eq!(frames.len(), 1, "the Final frame alone: {frames:?}");
    let done = the_final(frames.first())?;
    assert_eq!(
        sorted(branches_of(&done.branches)?),
        vec![
            seen("east", WireCode::Ok, WireExecuted::Yes, "", 1),
            seen("north", WireCode::Ok, WireExecuted::Yes, "", 1),
        ]
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_branch_that_failed_is_sent_with_its_failure_and_no_response() -> Test {
    let (cluster, mut responders) = cluster_of_groups(&["east", "south", "west"]).await?;
    let notice = Behaviour::by_group(
        "branch-frames-failed",
        &[
            ("south", &Behaviour::Panic("south-broke".to_owned())),
            ("west", &Behaviour::Gate("west-held".to_owned())),
        ],
    );

    let mut call = raw_notice(&cluster, Notices::ANNOUNCE, &notice, CALL_TIMEOUT).await?;
    let first = next_branch(&mut call.stream).await?;
    let second = next_branch(&mut call.stream).await?;
    responders[2].release("west-held").await?;
    let rest = frames_to_the_end(&mut call.stream).await?;

    assert_eq!(
        sorted(branches_of(&[first.clone(), second.clone()])?),
        vec![
            seen("east", WireCode::Ok, WireExecuted::Yes, "", 1),
            seen(
                "south",
                WireCode::ResponderFailed,
                WireExecuted::Unknown,
                "",
                1
            ),
        ],
        "one frame for each branch that ended while west was held"
    );
    let south = [&first, &second]
        .into_iter()
        .find(|branch| branch.group == "south")
        .ok_or("no frame for south")?;
    assert_eq!(
        south.payload,
        Vec::<u8>::new(),
        "a failed branch carries no response"
    );
    let west = branch_of(rest.first())?;
    assert_eq!(
        west.group, "west",
        "the last branch's frame precedes the Final"
    );
    assert_eq!(rest.len(), 2, "its frame, then the Final frame: {rest:?}");
    let done = the_final(rest.get(1))?;
    assert_eq!(done.branches.len(), 3);
    assert_frames_are_the_branches_of(&[first, second, west], done)?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_branch_that_retries_is_sent_once_at_its_end_and_not_for_the_attempt_that_failed() -> Test
{
    let (cluster, mut responders) =
        cluster_of_groups_with(retrying(4, retry_policy()), &["east", "south", "west"]).await?;
    let notice = Behaviour::by_group(
        "branch-frames-retry",
        &[
            (
                "south",
                &Behaviour::PanicOnFirstAttempt("south-broke".to_owned()),
            ),
            ("west", &Behaviour::Gate("west-held".to_owned())),
        ],
    );

    let mut call = raw_notice(
        &cluster,
        Notices::REPLICATE,
        &notice,
        LONGEST_CALL_ON_THE_CLOCK,
    )
    .await?;
    until_started(&responders, &notice).await?;
    let east = next_branch(&mut call.stream).await?;
    until_attempts_ended(&cluster, "RESPONDER_FAILED", 1.0).await?;
    until_call_watched(&cluster, 0, call.call_id).await?;
    cluster.advance_clock(UNDER_THE_LOWER_BOUND).await?;
    cluster.until_reapers_passed(ExpiryKind::RetryDue).await?;
    let south_before = branch_record(&cluster, call.call_id, "south").await?;
    until_the_retry_timers_sleep(&cluster).await?;
    cluster.advance_clock(PAST_THE_UPPER_BOUND).await?;
    past_the_avoiding_of_the_retry_of(&cluster, call.call_id, "south").await?;
    let south = bounded("the branch frame", GRACE, next_branch(&mut call.stream)).await??;
    responders[2].release("west-held").await?;
    let rest = frames_to_the_end(&mut call.stream).await?;

    assert_eq!(
        south_before,
        Some(backing_off_after_one_attempt()),
        "the first attempt of south failed and the retry waits"
    );
    assert_eq!(
        branches_of(&[east.clone(), south.clone()])?,
        vec![
            seen("east", WireCode::Ok, WireExecuted::Yes, "", 1),
            seen("south", WireCode::Ok, WireExecuted::Yes, "", 2),
        ],
        "east when it ended, and south once, at the end of the attempt that answered"
    );
    let west = branch_of(rest.first())?;
    assert_eq!(
        west.group, "west",
        "the last branch's frame precedes the Final"
    );
    assert_eq!(rest.len(), 2, "its frame, then the Final frame: {rest:?}");
    let done = the_final(rest.get(1))?;
    assert_eq!(done.branches.len(), 3);
    assert_frames_are_the_branches_of(&[east, south, west], done)?;
    Ok(())
}

/// Three groups collected `FIRST_OK`: `east` answers once released, which decides the call and cancels the
/// other two, which only end when they are released.
fn first_ok_notice(tag: &str) -> String {
    Behaviour::by_group(
        tag,
        &[
            ("east", &Behaviour::Gate("east-held".to_owned())),
            ("north", &Behaviour::AfterCancelled("north-held".to_owned())),
            ("south", &Behaviour::AfterCancelled("south-held".to_owned())),
        ],
    )
}

fn cancelled_by_the_collect(group: &str) -> Seen {
    seen(
        group,
        WireCode::Cancelled,
        WireExecuted::Unknown,
        "COLLECT_SATISFIED",
        1,
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_first_ok_broadcast_sends_the_deciding_branch_and_the_ones_it_cancelled_as_frames_before_the_final()
-> Test {
    let (cluster, mut responders) = cluster_of_groups(&["east", "north", "south"]).await?;
    let notice = first_ok_notice("first-ok-frames");

    let mut call = raw_notice(&cluster, Notices::PROBE, &notice, CALL_TIMEOUT).await?;
    until_started(&responders, &notice).await?;
    responders[0].release("east-held").await?;
    let frames = frames_to_the_end(&mut call.stream).await?;

    let branches: Vec<BranchResult> = frames
        .iter()
        .take(3)
        .map(|frame| branch_of(Some(frame)))
        .collect::<Result<_, _>>()?;
    assert_eq!(
        branches_of(&branches)?,
        vec![
            seen("east", WireCode::Ok, WireExecuted::Yes, "", 1),
            cancelled_by_the_collect("north"),
            cancelled_by_the_collect("south"),
        ],
        "no branch ended before the decision, so the three arrive at it, in the order of the dispatch, \
         the stopping ones with the outcome the decision fixed"
    );
    assert_eq!(
        frames.len(),
        4,
        "three frames, then the Final frame: {frames:?}"
    );
    let done = the_final(frames.get(3))?;
    assert_eq!(
        done.branches, branches,
        "every frame equals the entry of its group"
    );
    responders[1].release("north-held").await?;
    responders[2].release("south-held").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_that_attaches_after_the_decision_is_sent_every_branch_and_then_the_final() -> Test
{
    let (cluster, mut responders) = cluster_of_groups(&["east", "north", "south"]).await?;
    let notice = first_ok_notice("first-ok-attached-after");
    let mut call = raw_notice(&cluster, Notices::PROBE, &notice, CALL_TIMEOUT).await?;
    until_started(&responders, &notice).await?;
    responders[0].release("east-held").await?;
    let decided = broadcast_final_of(&mut call.stream).await?;

    let latecomer = cluster.raw_client(1).await?;
    let mut attaching = latecomer.attach();
    attaching
        .send(crate::support::attach_header_frame(call.call_id))
        .await?;
    crate::support::accepted_call_id(&mut attaching).await?;
    let frames = frames_to_the_end(&mut attaching).await?;

    let branches: Vec<BranchResult> = frames
        .iter()
        .take(3)
        .map(|frame| branch_of(Some(frame)))
        .collect::<Result<_, _>>()?;
    assert_eq!(
        frames.len(),
        4,
        "three frames, then the Final frame: {frames:?}"
    );
    assert_eq!(
        branches, decided.branches,
        "the same branches, in the order of the dispatch"
    );
    assert_eq!(the_final(frames.get(3))?.branches, decided.branches);
    responders[1].release("north-held").await?;
    responders[2].release("south-held").await?;
    Ok(())
}

/// A cluster of three nodes with a responder of each of `groups` that serves the `Notices` ops of the orders
/// contract, which a generated client calls.
async fn cluster_of_groups_serving_notices(
    groups: &[&str],
) -> Result<(Cluster, Responders), Box<dyn Error>> {
    let cluster = cluster_serving_contracts(groups.len() + 1).await?;
    let mut responders = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        responders.push(cluster.notices_responder(index + 1, group, 2)?);
    }
    for responder in &responders {
        responder.until_ready(GRACE).await?;
    }
    Ok((cluster, responders))
}

fn total(value: u32) -> orders_pb::Total {
    orders_pb::Total { value }
}

async fn next_of<S: Stream + Unpin>(stream: &mut S) -> Option<S::Item> {
    std::future::poll_fn(|cx| Pin::new(&mut *stream).poll_next(cx)).await
}

/// The group of a branch and what it answered, which is what the stub of a Broadcast shows of it.
fn shown(branch: &NoticesAnnounceBranch) -> Result<(String, u32), Box<dyn Error>> {
    match branch.result() {
        Ok(answered) => Ok((branch.group().to_owned(), answered.value)),
        Err(failure) => Err(format!("the branch of {} failed: {failure:?}", branch.group()).into()),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_generated_client_is_handed_one_result_per_group_and_collects_what_the_final_frame_carries()
-> Test {
    let (cluster, _responders) = cluster_of_groups_serving_notices(&["east", "north"]).await?;
    let caller = cluster.client(0).await?;

    let mut branches = NoticesClient::new(&caller)
        .announce(total(0))
        .timeout(LONG_CALL)
        .branches()
        .await
        .map_err(|failure| format!("{failure:?}"))?;
    let call_id = branches.call_id();
    let mut handed = Vec::new();
    while let Some(branch) = bounded("a branch", GRACE, next_of(&mut branches)).await? {
        handed.push(shown(&branch)?);
    }
    let collected = bounded("the call decided", GRACE, branches.collect())
        .await?
        .map_err(|failed| format!("{failed}"))?;
    let status = recorded(&cluster, 0, call_id).await?;

    handed.sort();
    assert_eq!(
        handed,
        [("east".to_owned(), 0), ("north".to_owned(), 0)],
        "one result for each group, as the group's responder answered"
    );
    let mut collected_branches = collected
        .branches()
        .iter()
        .map(shown)
        .collect::<Result<Vec<_>, _>>()?;
    collected_branches.sort();
    assert_eq!(collected_branches, handed);
    let mut carried: Vec<(String, u32)> = status
        .branches
        .iter()
        .map(|branch| {
            Ok((
                branch.group.clone(),
                orders_pb::Total::decode(branch.payload.as_slice())?.value,
            ))
        })
        .collect::<Result<_, prost::DecodeError>>()?;
    carried.sort();
    assert_eq!(
        carried, handed,
        "the branches the Final frame of the call carries"
    );
    assert_eq!(
        collected.outcome().encode_to_vec(),
        status.payload,
        "the response the call was decided with"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_generated_client_that_attached_again_midway_is_handed_no_branch_twice() -> Test {
    let (cluster, mut responders) = cluster_of_groups_serving_notices(&["east", "north"]).await?;
    let relay = FrameRelay::start(vec![cluster.data_address(0)]).await?;
    let cutter = Proxy::start(vec![relay.address()]).await?;
    let caller = cluster.client_through(&cutter.endpoint(), 0).await?;
    let held = notice_order(7);

    let mut branches = NoticesClient::new(&caller)
        .announce(total(7))
        .timeout(LONG_CALL)
        .branches()
        .await
        .map_err(|failure| format!("{failure:?}"))?;
    until_started(&responders, &held).await?;
    responders[0].release(&notice_gate(7)).await?;
    let first = bounded("the first branch", GRACE, next_of(&mut branches))
        .await?
        .ok_or("the call was decided before its first branch")?;
    let before_the_cut = relay.count(Rpc::Invoke, Direction::ToClient, "Branch")?;

    let second = {
        let (second, driven) = tokio::join!(next_of(&mut branches), async {
            cutter.cut_connections();
            let attached = relay
                .until_count(
                    "the branch that ended, sent again on the attached stream",
                    Rpc::Attach,
                    Direction::ToClient,
                    "Branch",
                    1,
                    GRACE,
                )
                .await;
            drop(responders[1].release(&notice_gate(7)).await);
            attached
        });
        driven?;
        second.ok_or("the call was decided before its second branch")?
    };
    let decided = bounded("the call decided", GRACE, next_of(&mut branches)).await?;
    let collected = bounded("the call collected", GRACE, branches.collect())
        .await?
        .map_err(|failed| format!("{failed}"))?;

    assert_eq!(shown(&first)?, ("east".to_owned(), 7));
    assert_eq!(shown(&second)?, ("north".to_owned(), 7));
    assert!(decided.is_none(), "no third branch");
    assert_eq!(before_the_cut, 1);
    assert_eq!(relay.count(Rpc::Invoke, Direction::ToNode, "Header")?, 1);
    assert_eq!(relay.count(Rpc::Attach, Direction::ToNode, "Header")?, 1);
    assert_eq!(
        relay.count(Rpc::Attach, Direction::ToClient, "Branch")?,
        2,
        "the attached stream carried the branch the caller had, and the one it had not"
    );
    assert_eq!(collected.branches().len(), 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_generated_client_whose_broadcast_ends_in_error_is_given_the_error_and_the_branches_it_was_sent()
-> Test {
    let (cluster, mut responders) = cluster_of_groups_serving_notices(&["east", "north"]).await?;
    let caller = cluster.client(0).await?;
    let held = notice_order(7);

    let mut branches = NoticesClient::new(&caller)
        .announce(total(7))
        .timeout(LONG_CALL)
        .branches()
        .await
        .map_err(|failure| format!("{failure:?}"))?;
    until_started(&responders, &held).await?;
    responders[0].release(&notice_gate(7)).await?;
    let first = bounded("the first branch", GRACE, next_of(&mut branches))
        .await?
        .ok_or("the call was decided before its first branch")?;
    caller
        .cancel(
            branches.call_id(),
            ostrel_sdk::CancelReason::try_from("no longer wanted".to_owned())?,
        )
        .await?;
    let failed = bounded("the call decided", GRACE, branches.collect())
        .await?
        .err()
        .ok_or("a cancelled call collected as a success")?;

    assert_eq!(shown(&first)?, ("east".to_owned(), 7));
    assert_eq!(
        failed.error().executed(),
        ostrel_sdk::Executed::Yes,
        "{failed}"
    );
    let (error, received) = failed.into_parts();
    assert!(
        matches!(&error, ostrel_sdk::CallError::Ostrel(failure) if failure.code() == ostrel_sdk::OutcomeCode::Cancelled),
        "{error:?}"
    );
    let mut received: Vec<_> = received
        .iter()
        .map(|branch| {
            let answered = branch.result().as_ref().ok().map(|total| total.value);
            let cancelled = matches!(
                branch.result(),
                Err(ostrel_sdk::CallError::Ostrel(failure)) if failure.code() == ostrel_sdk::OutcomeCode::Cancelled
            );
            (branch.group().to_owned(), answered, cancelled)
        })
        .collect();
    received.sort();
    assert_eq!(
        received,
        [
            ("east".to_owned(), Some(7), false),
            ("north".to_owned(), None, true)
        ],
        "the branch the caller was sent is not lost with the call, nor is the one the cancel ended"
    );
    Ok(())
}

fn announce_call(value: u32) -> Result<Call, Box<dyn Error>> {
    Ok(Call::of(
        OrdersNotices::ANNOUNCE.parse()?,
        total(value).encode_to_vec(),
    )
    .request_type("acme.orders.v1.Total".to_owned())
    .timeout(CallTimeout::try_from(LONG_CALL)?))
}

/// The payload of a call that ended with a response.
fn response_of(completion: Completion) -> Result<Vec<u8>, Box<dyn Error>> {
    match completion {
        Completion::Response(payload) => Ok(payload),
        other @ (Completion::Declared(_) | Completion::Failed(_)) => {
            Err(format!("the call ended {other:?}").into())
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_started_without_branches_on_a_broadcast_op_completes_with_the_outcome_of_the_call()
-> Test {
    let (cluster, mut responders) = cluster_of_groups_serving_notices(&["east", "north"]).await?;
    let caller = cluster.client(0).await?;
    let held = notice_order(7);

    let Attachment::Running(handle) = caller.start(announce_call(7)?).await? else {
        return Err("the call ended before it was waited on".into());
    };
    until_started(&responders, &held).await?;
    for responder in &mut responders {
        responder.release(&notice_gate(7)).await?;
    }
    let call_id = handle.call_id();
    let completion = bounded("the call ending", GRACE, handle.result()).await?;
    let status = recorded(&cluster, 0, call_id).await?;

    assert_eq!(
        response_of(completion)?,
        status.payload,
        "the response the call was decided with"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_attached_without_branches_to_a_running_broadcast_completes_with_the_outcome_of_the_call()
-> Test {
    let (cluster, mut responders) = cluster_of_groups_serving_notices(&["east", "north"]).await?;
    let caller = cluster.client(0).await?;
    let joining = cluster.client(1).await?;
    let held = notice_order(7);

    let started = caller.start_broadcast(announce_call(7)?).await?;
    until_started(&responders, &held).await?;
    let Attachment::Running(handle) = joining.attach(started.call_id(), None).await? else {
        return Err("the call ended before it was joined".into());
    };
    for responder in &mut responders {
        responder.release(&notice_gate(7)).await?;
    }
    let call_id = handle.call_id();
    let completion = bounded("the call ending", GRACE, handle.result()).await?;
    let status = recorded(&cluster, 0, call_id).await?;

    assert_eq!(
        response_of(completion)?,
        status.payload,
        "the response the call was decided with"
    );
    Ok(())
}
