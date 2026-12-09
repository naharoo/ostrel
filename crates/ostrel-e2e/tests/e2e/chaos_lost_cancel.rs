//! A cancel whose notice is lost still stops the attempt at its responder: the node that holds the responder's
//! Session drops every `CancelAttempt` notice it is sent, says so, and the handler is told by the answer to the
//! next heartbeat of the responder, which says `CANCEL_REQUESTED` of an attempt that is stopping. The responders
//! heartbeat on real time, so nothing orders the arrival of that answer except the condition the scenario waits
//! for, the handler told, which the scenario reads only after the node said it dropped the notice.
//!
//! A seed chooses the node that drops (the node the responder reaches the cluster through), the node the caller
//! is connected to, and the point: the cancel of a running unicast attempt, or the cancel of a Broadcast whose
//! branch of one group is on the node that drops, the others being told by their notices; every handler reads the
//! cancel's reason.

use ostrel_e2e::chaos::{Chaos, REPLAY_VAR, seed_of_case};
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::interference::Interventions;
use ostrel_e2e::node::Node;
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{
    CallState as WireState, Executed as WireExecuted, OutcomeCode as WireCode,
};
use ostrel_sdk::{CancelReason, Completion, OutcomeCode};
use ostrel_testkit::broadcast_contract::Notices;

use crate::broadcast::notice_header;
use crate::support::{
    LONGEST_CALL, Test, accepted, accepted_frame, broadcast_final_of, cancel_frame,
    cluster_serving_broadcast_with, cluster_with, create_call, on_a_manual_clock, recorded, triple,
    until_groups_serve, with_tokens_out_of_reach_of_the_clock,
};

const NODES: usize = 4;

/// The shared seeds draw the unicast point with the caller on the dropping node in no case, and this family needs
/// each point both with the caller on the node that drops and on another: these seeds reach every pair, every
/// node that drops and every node of the caller.
const LOST_CANCEL_SEEDS: [u64; 5] = [1, 2, 20, 7, 12];
const GROUPS: [&str; 3] = ["east", "north", "south"];
const DROPPED: &str = "dropped CancelAttempt";
const CANCEL_REASON: &str = "no longer wanted";

/// What the responder reports of an attempt that was stopped by the cancel with `CANCEL_REASON`: the line says
/// why, so a node that answered the heartbeat with `GONE` instead of `CANCEL_REQUESTED` shows in it.
fn stopped_line(order: &str) -> String {
    format!("stopped {order}: the call was cancelled: {CANCEL_REASON}")
}

async fn until_completed(cluster: &Cluster, node: usize, call_id: CallId) -> Test {
    until("the call completed in the Backend", GRACE, || async {
        let status = recorded(cluster, node, call_id).await.ok()?;
        (status.state() == WireState::Completed).then_some(())
    })
    .await?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Point {
    RunningUnicastAttempt,
    RunningBranchesOfABroadcast,
}

const POINTS: [Point; 2] = [
    Point::RunningUnicastAttempt,
    Point::RunningBranchesOfABroadcast,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Schedule {
    /// The node that drops the notices: the one the responder, or the first group's, reaches the cluster through.
    dropping_node: usize,
    caller_node: usize,
    point: Point,
}

fn schedule_of(chaos: &mut Chaos) -> Schedule {
    Schedule {
        dropping_node: chaos.which_of("node that drops", [0_usize, 1, 2, 3]),
        caller_node: chaos.which_of("caller node", [0_usize, 1, 2, 3]),
        point: chaos.at_which_of("point", POINTS),
    }
}

fn options() -> ostrel_e2e::cluster::ClusterOptions {
    with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(NODES))
}

fn pid_of(cluster: &Cluster, node: usize) -> Result<u32, Box<dyn std::error::Error>> {
    Ok(cluster
        .nodes
        .get(node)
        .and_then(Node::pid)
        .ok_or("the dropping node has no process")?)
}

async fn run(case: usize) -> Test {
    let replay = std::env::var(REPLAY_VAR).ok();
    let seed = match replay.as_deref() {
        Some(_) => seed_of_case(case, replay.as_deref())?,
        None => *LOST_CANCEL_SEEDS
            .get(case)
            .ok_or("the case has no committed seed")?,
    };
    let mut chaos = Chaos::seeded(seed);
    let schedule = schedule_of(&mut chaos);
    let played = match schedule.point {
        Point::RunningUnicastAttempt => unicast(schedule).await,
        Point::RunningBranchesOfABroadcast => broadcast(schedule).await,
    };
    played.map_err(|failed| format!("{failed}; {} => {schedule:?}", chaos.schedule()).into())
}

/// The attempt of a unicast call runs, its node drops the notice of the cancel, and the handler is told once the
/// heartbeat of the responder is answered `CANCEL_REQUESTED`.
async fn unicast(schedule: Schedule) -> Test {
    let cluster = cluster_with(options()).await?;
    let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
    let mut responder = cluster.responder(schedule.dropping_node, "warehouse", 4)?;
    let caller = cluster.client(schedule.caller_node).await?;
    cluster.until_serving(&caller).await?;
    let order = Behaviour::AfterCancelled("held".to_owned()).order_id("lost-cancel");
    let first = accepted(&caller, create_call(&order, LONGEST_CALL)?).await?;
    let call_id = first.call_id();
    responder
        .event("the handler starting", &format!("started {order}"), GRACE)
        .await?;

    let pid = pid_of(&cluster, schedule.dropping_node)?;
    interventions.drop_notifications(pid, "CancelAttempt")?;
    first
        .cancel(CancelReason::try_from(CANCEL_REASON.to_owned())?)
        .await?;
    interventions.until_acknowledged(pid, DROPPED).await?;
    responder
        .event(
            "the handler told of the cancel by the heartbeat",
            &format!("cancelled {order}"),
            GRACE,
        )
        .await?;
    responder
        .event(
            "the handler told why it was stopped",
            &stopped_line(&order),
            GRACE,
        )
        .await?;
    responder.release("held").await?;

    let ended = bounded("the cancelled call ending", GRACE, first.result()).await?;
    let Completion::Failed(failure) = ended else {
        return Err(format!("the cancelled call was expected to fail: {ended:?}").into());
    };
    assert_eq!(failure.code(), OutcomeCode::Cancelled);
    until_completed(&cluster, schedule.caller_node, call_id).await?;
    responder.exactly(&format!("started {order}"), 1).await?;
    Ok(())
}

/// Every branch of a Broadcast runs and the caller cancels it: the node that drops loses the notice of the
/// branch of the group that reaches the cluster through it, whose handler is told by its heartbeat, and the
/// other branches are told by their notices, each with the reason of the cancel.
async fn broadcast(schedule: Schedule) -> Test {
    let cluster = cluster_serving_broadcast_with(options()).await?;
    let interventions = Interventions::in_dir(cluster.dir().to_path_buf());
    let mut responders: Vec<ResponderProcess> = Vec::new();
    for (group, name) in GROUPS.iter().enumerate() {
        let node = (schedule.dropping_node + group) % NODES;
        responders.push(cluster.broadcast_responder(node, name, 2)?);
    }
    until_groups_serve(&cluster, Notices::ANNOUNCE, &GROUPS).await?;
    let notice = Behaviour::AfterCancelled("held".to_owned()).order_id("lost-cancel");
    let client = cluster.raw_client(schedule.caller_node).await?;
    let mut stream = client.invoke();
    stream
        .send(notice_header(Notices::ANNOUNCE, &notice, LONGEST_CALL)?)
        .await?;
    let accepted = accepted_frame(&mut stream).await?;
    for responder in &responders {
        responder
            .event("the branch starting", &format!("started {notice}"), GRACE)
            .await?;
    }

    let pid = pid_of(&cluster, schedule.dropping_node)?;
    interventions.drop_notifications(pid, "CancelAttempt")?;
    stream.send(cancel_frame(CANCEL_REASON)).await?;
    interventions.until_acknowledged(pid, DROPPED).await?;
    for responder in &responders {
        responder
            .event(
                "the cancel reaching the branch",
                &format!("cancelled {notice}"),
                GRACE,
            )
            .await?;
    }
    for responder in &responders {
        responder
            .event(
                "the branch told why it was stopped",
                &stopped_line(&notice),
                GRACE,
            )
            .await?;
    }
    for responder in &mut responders {
        responder.release("held").await?;
    }
    let done = broadcast_final_of(&mut stream).await?;

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Cancelled, WireExecuted::Unknown, ""),
        "{outcome:?}"
    );
    until_completed(&cluster, schedule.caller_node, accepted.call_id.parse()?).await?;
    for responder in &responders {
        responder.exactly(&format!("started {notice}"), 1).await?;
    }
    Ok(())
}

macro_rules! case {
    ($name:ident, $index:expr, $seed:expr) => {
        const _: () = assert!(
            LOST_CANCEL_SEEDS[$index] == $seed,
            "the case is named after its seed"
        );

        #[tokio::test(flavor = "multi_thread")]
        async fn $name() -> Test {
            run($index).await
        }
    };
}

case!(seed_1, 0, 1);
case!(seed_2, 1, 2);
case!(seed_20, 2, 20);
case!(seed_7, 3, 7);
case!(seed_12, 4, 12);

#[test]
fn the_committed_seeds_reach_each_point_with_the_caller_on_the_dropping_node_and_not_on_it() {
    let schedules: Vec<Schedule> = LOST_CANCEL_SEEDS
        .iter()
        .map(|seed| schedule_of(&mut Chaos::seeded(*seed)))
        .collect();
    for point in POINTS {
        for caller_on_the_dropping_node in [true, false] {
            assert!(
                schedules.iter().any(|s| s.point == point
                    && (s.caller_node == s.dropping_node) == caller_on_the_dropping_node),
                "{point:?} with the caller on the dropping node: {caller_on_the_dropping_node}"
            );
        }
    }
    for node in 0..NODES {
        assert!(
            schedules.iter().any(|s| s.dropping_node == node),
            "node {node} drops"
        );
        assert!(
            schedules.iter().any(|s| s.caller_node == node),
            "caller on node {node}"
        );
    }
}
