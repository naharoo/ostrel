//! Each collect policy at the deadline of its call with a group dead: the dead group's branch is
//! `DEADLINE_EXCEEDED` and the call ends `INCOMPLETE` at once, the lease of the dead group being nowhere near its
//! end, so that no reaper, redelivery or `RESPONDER_LOST` decides it.

use std::time::Duration;

use ostrel_backend::types::ExpiryKind;
use ostrel_contract_fixtures::broadcast_contract::Notices;
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::{GRACE, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, OutcomeCode as WireCode,
};

use crate::broadcast::{
    CALL_TIMEOUT_ON_THE_CLOCK, Responders, branch_record, branches_of, cluster_of_groups_with,
    on_a_manual_clock, raw_notice, seen, sorted, until_started,
};
use crate::support::{Test, broadcast_final_of, recorded, triple, until_call_watched};

const PAST_THE_DEADLINE: Duration = Duration::from_secs(1);

async fn kill_the_responder_of(
    cluster: &Cluster,
    op: &str,
    group: &str,
    responder: &mut ResponderProcess,
) -> Test {
    let session = cluster.session_serving(op, group).await?;
    cluster.kill_responder(responder, None, &session).await?;
    Ok(())
}

async fn until_branch_completed(
    cluster: &Cluster,
    call_id: ostrel_gateway_proto::identifiers::CallId,
    group: &str,
) -> Test {
    until("a branch completed", GRACE, || async {
        let record = branch_record(cluster, call_id, group).await.ok()??;
        (record.state == "COMPLETED").then_some(())
    })
    .await?;
    Ok(())
}

async fn started_and_killed(
    cluster: &Cluster,
    responders: &mut Responders,
    op: &str,
    notice: &str,
    dead: (usize, &str),
) -> Test {
    until_started(responders, notice).await?;
    let responder = responders
        .get_mut(dead.0)
        .ok_or("the responder to kill is no responder")?;
    kill_the_responder_of(cluster, op, dead.1, responder).await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_all_broadcast_with_a_group_dead_ends_incomplete_at_its_deadline_with_the_dead_branch_deadline_exceeded()
-> Test {
    let (cluster, mut responders) =
        cluster_of_groups_with(on_a_manual_clock(4), &["east", "north", "south"]).await?;
    let notice = Behaviour::by_group(
        "all-dead",
        &[("south", &Behaviour::Gate("south-held".to_owned()))],
    );
    let mut call = raw_notice(
        &cluster,
        Notices::ANNOUNCE,
        &notice,
        CALL_TIMEOUT_ON_THE_CLOCK,
    )
    .await?;
    started_and_killed(
        &cluster,
        &mut responders,
        Notices::ANNOUNCE,
        &notice,
        (2, "south"),
    )
    .await?;
    for group in ["east", "north"] {
        until_branch_completed(&cluster, call.call_id, group).await?;
    }

    until_call_watched(&cluster, 0, call.call_id).await?;
    cluster
        .advance_clock_once_reapers_sleep(
            ExpiryKind::CallDeadline,
            CALL_TIMEOUT_ON_THE_CLOCK + PAST_THE_DEADLINE,
        )
        .await?;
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
                WireCode::DeadlineExceeded,
                WireExecuted::Unknown,
                "",
                1
            ),
        ]
    );
    assert_eq!(
        recorded(&cluster, 0, call.call_id).await?.state(),
        WireState::Completed
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_first_ok_broadcast_with_a_group_dead_and_no_branch_ok_ends_incomplete_at_its_deadline()
-> Test {
    let (cluster, mut responders) =
        cluster_of_groups_with(on_a_manual_clock(4), &["east", "north", "south"]).await?;
    let notice = Behaviour::by_group(
        "first-ok-dead",
        &[
            (
                "east",
                &Behaviour::PanicAfterGate {
                    gate: "east-held".to_owned(),
                    marker: "east-broke".to_owned(),
                },
            ),
            ("north", &Behaviour::Gate("north-held".to_owned())),
            ("south", &Behaviour::Hang),
        ],
    );
    let mut call = raw_notice(&cluster, Notices::PROBE, &notice, CALL_TIMEOUT_ON_THE_CLOCK).await?;
    started_and_killed(
        &cluster,
        &mut responders,
        Notices::PROBE,
        &notice,
        (1, "north"),
    )
    .await?;
    responders[0].release("east-held").await?;
    until_branch_completed(&cluster, call.call_id, "east").await?;

    until_call_watched(&cluster, 0, call.call_id).await?;
    cluster
        .advance_clock_once_reapers_sleep(
            ExpiryKind::CallDeadline,
            CALL_TIMEOUT_ON_THE_CLOCK + PAST_THE_DEADLINE,
        )
        .await?;
    let done = broadcast_final_of(&mut call.stream).await?;

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Incomplete, WireExecuted::Unknown, ""),
        "{outcome:?}"
    );
    assert_eq!(outcome.attempts, 3);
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
                WireCode::DeadlineExceeded,
                WireExecuted::Unknown,
                "",
                1
            ),
            seen(
                "south",
                WireCode::DeadlineExceeded,
                WireExecuted::Unknown,
                "",
                1
            ),
        ]
    );
    assert_eq!(
        recorded(&cluster, 0, call.call_id).await?.state(),
        WireState::Completed
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_quorum_broadcast_one_answer_short_with_a_group_dead_ends_incomplete_at_its_deadline()
-> Test {
    let (cluster, mut responders) =
        cluster_of_groups_with(on_a_manual_clock(4), &["east", "north", "south"]).await?;
    let notice = Behaviour::by_group(
        "quorum-dead",
        &[
            ("north", &Behaviour::Gate("north-held".to_owned())),
            ("south", &Behaviour::Hang),
        ],
    );
    let mut call = raw_notice(
        &cluster,
        Notices::CONFIRM,
        &notice,
        CALL_TIMEOUT_ON_THE_CLOCK,
    )
    .await?;
    started_and_killed(
        &cluster,
        &mut responders,
        Notices::CONFIRM,
        &notice,
        (1, "north"),
    )
    .await?;
    until_branch_completed(&cluster, call.call_id, "east").await?;

    until_call_watched(&cluster, 0, call.call_id).await?;
    cluster
        .advance_clock_once_reapers_sleep(
            ExpiryKind::CallDeadline,
            CALL_TIMEOUT_ON_THE_CLOCK + PAST_THE_DEADLINE,
        )
        .await?;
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
            seen(
                "north",
                WireCode::DeadlineExceeded,
                WireExecuted::Unknown,
                "",
                1
            ),
            seen(
                "south",
                WireCode::DeadlineExceeded,
                WireExecuted::Unknown,
                "",
                1
            ),
        ]
    );
    assert_eq!(
        recorded(&cluster, 0, call.call_id).await?.state(),
        WireState::Completed
    );
    Ok(())
}
