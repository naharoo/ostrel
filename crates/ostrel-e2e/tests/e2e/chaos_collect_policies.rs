//! Each collect policy decides the Broadcast the spec says it decides when every responder of one group is killed
//! after its branch was claimed. A seed chooses the group that dies, the node its responder reaches the cluster
//! through, and the node the caller is connected to; the point is the same in every case, the branch claimed and
//! running, which the scenario observed before it killed anything.
//!
//! The ops of the broadcast contract that collect deliver at most once, so a branch whose responder died ends
//! `RESPONDER_LOST` with the lease of its attempt, which only the manual clock ends; the branch of the one that
//! delivers at least once is redelivered to a standby of its group. A policy that the surviving branches satisfy
//! decides at once and cancels the branch of the dead group (`COLLECT_SATISFIED`); a policy that needs the dead
//! group's branch decides when its lease ends.

use ostrel_core::armed_waits::KEEPALIVE_LABEL;
use ostrel_e2e::chaos::Chaos;
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::raw_client::{RawClient, RawStream};
use ostrel_e2e::responder_process::ResponderProcess;
use ostrel_e2e::session_fence::Dead;
use ostrel_e2e::wait::{GRACE, Stalled, bounded};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::{
    BranchResult, Executed as WireExecuted, Final, InvokeClientFrame, InvokeServerFrame,
    OutcomeCode as WireCode,
};
use ostrel_testkit::broadcast_contract::Notices;

use crate::broadcast::notice_header;
use crate::chaos_support::{seed_case, seeded_schedule, until_completed};
use crate::support::{
    BROADCAST_FINAL_BOUND, LONGEST_CALL, Test, accepted_frame, branch_frames_of,
    broadcast_final_after, broadcast_final_of, broadcast_final_within,
    cluster_serving_broadcast_with, on_a_manual_clock, triple, until_groups_serve,
    with_tokens_out_of_reach_of_the_clock,
};

const GROUPS: [&str; 3] = ["east", "north", "south"];
const NODES: usize = 4;

/// One run of a plan per seed is a cluster of four nodes and three responders: these four seeds are the fewest
/// that reach every group that dies, every node it is hit through, a caller on the node of the dead group, on a
/// node of a surviving group and on a node with no responder, and a standby on another node than the dead
/// responder's.
const COLLECT_SEEDS: [u64; 4] = [1, 3, 32, 9];
/// A branch as an assertion reads it: group, code, what was executed, detail code and attempts.
type Seen = (String, WireCode, WireExecuted, String, u32);

const COLLECT_SATISFIED: &str = "COLLECT_SATISFIED";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Schedule {
    /// The group whose responders die.
    killed: usize,
    /// The node the responders of the first group reach the cluster through; the others follow in order.
    first_group_node: usize,
    caller_node: usize,
    /// The node the standby of the dead group reaches the cluster through, where a branch is redelivered.
    standby_node: usize,
}

fn schedule_of(chaos: &mut Chaos) -> Schedule {
    Schedule {
        killed: chaos.which_of("group killed", [0_usize, 1, 2]),
        caller_node: chaos.which_of("caller node", [0_usize, 1, 2, 3]),
        first_group_node: chaos.which_of("node of the first group", [0_usize, 1, 2, 3]),
        standby_node: chaos.which_of("node of the standby", [0_usize, 1, 2, 3]),
    }
}

impl Schedule {
    fn node_of_group(&self, group: usize) -> usize {
        (self.first_group_node + group) % NODES
    }

    /// The node the responders of the dead group reach the cluster through.
    fn node_hit(&self) -> usize {
        self.node_of_group(self.killed)
    }

    /// The groups that live, the one that comes first and the one that comes second.
    fn survivors(&self) -> (usize, usize) {
        let mut living = (0..GROUPS.len()).filter(|group| *group != self.killed);
        (
            living.next().unwrap_or_default(),
            living.next().unwrap_or_default(),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Killed,
    First,
    Second,
}

impl Role {
    const ALL: [Self; 3] = [Self::Killed, Self::First, Self::Second];

    fn gate(self) -> &'static str {
        match self {
            Self::Killed => "killed-held",
            Self::First => "first-held",
            Self::Second => "second-held",
        }
    }

    fn group_of(self, schedule: &Schedule) -> usize {
        let (first, second) = schedule.survivors();
        match self {
            Self::Killed => schedule.killed,
            Self::First => first,
            Self::Second => second,
        }
    }
}

/// What a branch ended with, by the role of its group.
type Branch = (WireCode, WireExecuted, &'static str, u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decided {
    /// The branches that live satisfy the policy: the call is decided before the lease of the dead one ends.
    BeforeTheLeaseEnds,
    /// The policy needs the branch of the dead group, which ends with its lease.
    WhenTheLeaseEnds,
}

struct Plan {
    op: &'static str,
    scripts: [Behaviour; 3],
    /// The survivors whose handlers are let answer before anything is read.
    answering: &'static [Role],
    /// The survivors whose handlers are let fail, once the branch of the dead group is claimed and its responder
    /// dead: a branch cancelled by the collect before it is claimed never starts.
    failing: &'static [Role],
    /// A survivor that is told to stop by the collect, and is let go once it was.
    cancelled: Option<Role>,
    decided: Decided,
    outcome: (WireCode, WireExecuted),
    attempts: u32,
    branches: [Branch; 3],
}

const LOST: Branch = (WireCode::ResponderLost, WireExecuted::Unknown, "", 1);
const OK: Branch = (WireCode::Ok, WireExecuted::Yes, "", 1);
const FAILED: Branch = (WireCode::ResponderFailed, WireExecuted::Unknown, "", 1);
const CANCELLED: Branch = (
    WireCode::Cancelled,
    WireExecuted::Unknown,
    COLLECT_SATISFIED,
    1,
);

fn failing_after(role: Role, marker: &str) -> Behaviour {
    Behaviour::PanicAfterGate {
        gate: role.gate().to_owned(),
        marker: marker.to_owned(),
    }
}

fn held(role: Role) -> Behaviour {
    Behaviour::Gate(role.gate().to_owned())
}

/// `ALL`: the dead branch must end, and the call is `INCOMPLETE`.
fn all() -> Plan {
    Plan {
        op: Notices::ANNOUNCE,
        scripts: Role::ALL.map(held),
        answering: &[Role::First, Role::Second],
        failing: &[],
        cancelled: None,
        decided: Decided::WhenTheLeaseEnds,
        outcome: (WireCode::Incomplete, WireExecuted::Yes),
        attempts: 3,
        branches: [LOST, OK, OK],
    }
}

/// `FIRST_OK`, the first survivor answering: the call is `OK` at once and the other branches are cancelled.
fn first_ok_answered_by_a_survivor() -> Plan {
    Plan {
        op: Notices::PROBE,
        scripts: [
            held(Role::Killed),
            held(Role::First),
            Behaviour::AfterCancelled(Role::Second.gate().to_owned()),
        ],
        answering: &[Role::First],
        failing: &[],
        cancelled: Some(Role::Second),
        decided: Decided::BeforeTheLeaseEnds,
        outcome: (WireCode::Ok, WireExecuted::Yes),
        attempts: 3,
        branches: [CANCELLED, OK, CANCELLED],
    }
}

/// `FIRST_OK`, no survivor answering `OK`: the call is `INCOMPLETE` once the dead branch has ended.
fn first_ok_with_only_failures_left() -> Plan {
    Plan {
        op: Notices::PROBE,
        scripts: [
            held(Role::Killed),
            Behaviour::Panic("first-broke".to_owned()),
            Behaviour::Panic("second-broke".to_owned()),
        ],
        answering: &[],
        failing: &[],
        cancelled: None,
        decided: Decided::WhenTheLeaseEnds,
        outcome: (WireCode::Incomplete, WireExecuted::Unknown),
        attempts: 3,
        branches: [LOST, FAILED, FAILED],
    }
}

/// `QUORUM(2)`, both survivors answering: the call is `OK` at once and the dead branch is cancelled.
fn quorum_reached_by_the_survivors() -> Plan {
    Plan {
        op: Notices::CONFIRM,
        scripts: Role::ALL.map(held),
        answering: &[Role::First, Role::Second],
        failing: &[],
        cancelled: None,
        decided: Decided::BeforeTheLeaseEnds,
        outcome: (WireCode::Ok, WireExecuted::Yes),
        attempts: 3,
        branches: [CANCELLED, OK, OK],
    }
}

/// `QUORUM(2)`, both survivors failing: the quorum is out of reach though the dead branch has not ended, so the
/// call is `INCOMPLETE` at once and the dead branch is cancelled.
fn quorum_out_of_reach_at_once() -> Plan {
    Plan {
        op: Notices::CONFIRM,
        scripts: [
            held(Role::Killed),
            failing_after(Role::First, "first-broke"),
            failing_after(Role::Second, "second-broke"),
        ],
        answering: &[],
        failing: &[Role::First, Role::Second],
        cancelled: None,
        decided: Decided::BeforeTheLeaseEnds,
        outcome: (WireCode::Incomplete, WireExecuted::Unknown),
        attempts: 3,
        branches: [CANCELLED, FAILED, FAILED],
    }
}

/// `QUORUM(2)`, one survivor answering and one failing: the quorum is not out of reach, since the dead branch
/// could still answer, so nothing decides the call until the lease of that branch ends, and then it is
/// `INCOMPLETE`.
fn quorum_open_for_the_dead_branch() -> Plan {
    Plan {
        op: Notices::CONFIRM,
        scripts: [
            held(Role::Killed),
            held(Role::First),
            failing_after(Role::Second, "second-broke"),
        ],
        answering: &[Role::First],
        failing: &[Role::Second],
        cancelled: None,
        decided: Decided::WhenTheLeaseEnds,
        outcome: (WireCode::Incomplete, WireExecuted::Yes),
        attempts: 3,
        branches: [LOST, OK, FAILED],
    }
}

fn group_name(group: usize) -> &'static str {
    GROUPS.get(group).copied().unwrap_or_default()
}

fn seeded(case: usize) -> Result<(Schedule, Chaos), Box<dyn std::error::Error>> {
    seeded_schedule(case, &COLLECT_SEEDS, schedule_of)
}

fn options() -> ostrel_e2e::cluster::ClusterOptions {
    with_tokens_out_of_reach_of_the_clock(on_a_manual_clock(NODES))
}

/// A cluster with one responder in each group, each reaching it through the node the schedule says.
async fn serving_groups(
    schedule: Schedule,
    op: &str,
) -> Result<(Cluster, Vec<ResponderProcess>), Box<dyn std::error::Error>> {
    let cluster = cluster_serving_broadcast_with(options()).await?;
    let mut responders = Vec::new();
    for (group, name) in GROUPS.iter().enumerate() {
        responders.push(cluster.broadcast_responder(schedule.node_of_group(group), name, 2)?);
    }
    until_groups_serve(&cluster, op, &GROUPS).await?;
    Ok((cluster, responders))
}

/// Sends the Broadcast `notice` of `op` through the caller's node and answers once it was accepted.
async fn sent(
    cluster: &Cluster,
    schedule: Schedule,
    op: &str,
    notice: &str,
) -> Result<
    (
        RawClient,
        RawStream<InvokeClientFrame, InvokeServerFrame>,
        CallId,
    ),
    Box<dyn std::error::Error>,
> {
    let client = cluster.raw_client(schedule.caller_node).await?;
    let mut stream = client.invoke();
    stream
        .send(notice_header(op, notice, LONGEST_CALL)?)
        .await?;
    let accepted = accepted_frame(&mut stream).await?;
    Ok((client, stream, accepted.call_id.parse()?))
}

/// The group, code, executed, detail code and attempts of each branch, by group.
fn seen(branches: &[BranchResult]) -> Result<Vec<Seen>, Box<dyn std::error::Error>> {
    let mut seen = Vec::new();
    for branch in branches {
        let outcome = branch.outcome.as_ref().ok_or("a branch has no outcome")?;
        seen.push((
            branch.group.clone(),
            outcome.code(),
            outcome.executed(),
            outcome.detail_code.clone(),
            outcome.attempts,
        ));
    }
    seen.sort();
    Ok(seen)
}

fn wanted(schedule: &Schedule, branches: &[Branch; 3]) -> Vec<Seen> {
    let mut wanted: Vec<_> = Role::ALL
        .iter()
        .zip(branches)
        .map(|(role, (code, executed, detail, attempts))| {
            (
                GROUPS
                    .get(role.group_of(schedule))
                    .copied()
                    .unwrap_or_default()
                    .to_owned(),
                *code,
                *executed,
                (*detail).to_owned(),
                *attempts,
            )
        })
        .collect();
    wanted.sort();
    wanted
}

async fn the_final(
    stream: &mut RawStream<InvokeClientFrame, InvokeServerFrame>,
) -> Result<Final, Box<dyn std::error::Error>> {
    broadcast_final_of(stream).await
}

async fn play(schedule: Schedule, plan: Plan) -> Test {
    let (cluster, mut responders) = serving_groups(schedule, plan.op).await?;
    let [killed_script, first_script, second_script] = &plan.scripts;
    let notice = Behaviour::by_group(
        "collect",
        &[
            (group_name(schedule.killed), killed_script),
            (group_name(schedule.survivors().0), first_script),
            (group_name(schedule.survivors().1), second_script),
        ],
    );
    let started = format!("started {notice}");
    let (_client, mut stream, call_id) = sent(&cluster, schedule, plan.op, &notice).await?;
    for responder in &responders {
        responder
            .event("the branch starting", &started, GRACE)
            .await?;
    }

    let session = cluster
        .session_serving(plan.op, group_name(schedule.killed))
        .await?;
    let killed = cluster
        .kill_responder(
            responders
                .get_mut(schedule.killed)
                .ok_or("no responder of the killed group")?,
            None,
            &session,
        )
        .await?;
    let call = call_id.to_string();
    let dead = [Dead::new(&killed, &call)];
    for role in plan.answering {
        let responder = responders
            .get_mut(role.group_of(&schedule))
            .ok_or("no responder of a surviving group")?;
        responder.release(role.gate()).await?;
        responder
            .event(
                "the surviving branch answering",
                &format!("finished {notice}"),
                GRACE,
            )
            .await?;
    }

    for role in plan.failing {
        responders
            .get_mut(role.group_of(&schedule))
            .ok_or("no responder of a surviving group")?
            .release(role.gate())
            .await?;
    }
    let done = match plan.decided {
        Decided::BeforeTheLeaseEnds => {
            let done = the_final(&mut stream).await?;
            if let Some(role) = plan.cancelled {
                let responder = responders
                    .get_mut(role.group_of(&schedule))
                    .ok_or("no responder of a cancelled group")?;
                responder
                    .event(
                        "the cancel reaching the branch",
                        &format!("cancelled {notice}"),
                        GRACE,
                    )
                    .await?;
                responder.release(role.gate()).await?;
            }
            cluster
                .advance_clock_past_the_lease(plan.op, 2, &dead)
                .await?;
            done
        }
        Decided::WhenTheLeaseEnds => {
            let (first, second) = schedule.survivors();
            let ended =
                branch_frames_of(&mut stream, &[group_name(first), group_name(second)]).await?;
            cluster
                .advance_clock_past_the_lease(plan.op, 2, &dead)
                .await?;
            broadcast_final_after(&mut stream, ended, BROADCAST_FINAL_BOUND).await?
        }
    };

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (plan.outcome.0, plan.outcome.1, ""),
        "{outcome:?}"
    );
    assert_eq!(outcome.attempts, plan.attempts);
    assert_eq!(seen(&done.branches)?, wanted(&schedule, &plan.branches));
    until_completed(&cluster, schedule.caller_node, call_id).await?;
    for responder in &responders {
        responder.exactly(&started, 1).await?;
    }
    Ok(())
}

async fn run(case: usize, plan: fn() -> Plan) -> Test {
    let (schedule, chaos) = seeded(case)?;
    play(schedule, plan())
        .await
        .map_err(|failed| format!("{failed}; {} => {schedule:?}", chaos.schedule()).into())
}

/// A Broadcast that delivers at least once and collects `ALL`: the branch of the dead group is redelivered to a
/// standby of its group once its lease ended, and the call is `OK` with that branch's second attempt.
async fn redelivered(case: usize) -> Test {
    let (schedule, chaos) = seeded(case)?;
    play_redelivery(schedule)
        .await
        .map_err(|failed| format!("{failed}; {} => {schedule:?}", chaos.schedule()).into())
}

async fn play_redelivery(schedule: Schedule) -> Test {
    let (cluster, mut responders) = serving_groups(schedule, Notices::REPLICATE).await?;
    let notice = Behaviour::by_group(
        "collect-redelivered",
        &[(group_name(schedule.killed), &held(Role::Killed))],
    );
    let started = format!("started {notice}");
    let (_client, mut stream, call_id) =
        sent(&cluster, schedule, Notices::REPLICATE, &notice).await?;
    for responder in &responders {
        responder
            .event("the branch starting", &started, GRACE)
            .await?;
    }
    let session = cluster
        .session_serving(Notices::REPLICATE, group_name(schedule.killed))
        .await?;
    let mut standby = cluster.broadcast_responder(
        schedule.standby_node,
        GROUPS.get(schedule.killed).ok_or("no such group")?,
        2,
    )?;
    standby.until_ready(GRACE).await?;
    let killed = cluster
        .kill_responder(
            responders
                .get_mut(schedule.killed)
                .ok_or("no responder of the killed group")?,
            None,
            &session,
        )
        .await?;
    let call = call_id.to_string();
    cluster
        .advance_clock_past_the_lease(
            Notices::REPLICATE,
            GROUPS.len(),
            &[Dead::new(&killed, &call)],
        )
        .await?;
    standby
        .event("the redelivered branch starting", &started, GRACE)
        .await?;
    standby.release(Role::Killed.gate()).await?;
    let done = the_final(&mut stream).await?;

    let outcome = done.outcome.as_ref().ok_or("no outcome")?;
    assert_eq!(
        triple(outcome),
        (WireCode::Ok, WireExecuted::Yes, ""),
        "{outcome:?}"
    );
    assert_eq!(outcome.attempts, 4);
    let mut expected: Vec<_> = GROUPS
        .iter()
        .enumerate()
        .map(|(group, name)| {
            (
                (*name).to_owned(),
                WireCode::Ok,
                WireExecuted::Yes,
                String::new(),
                if group == schedule.killed { 2 } else { 1 },
            )
        })
        .collect();
    expected.sort();
    assert_eq!(seen(&done.branches)?, expected);
    until_completed(&cluster, schedule.caller_node, call_id).await?;
    for responder in responders.iter().chain(std::iter::once(&standby)) {
        responder.exactly(&started, 1).await?;
    }
    Ok(())
}

/// How many keepalives the stream of the caller is moved to before nothing is moved any more.
const KEEPALIVES: usize = 3;

/// The helper that reads the `Final` frame of a Broadcast stalls with its own bound when nothing decides the
/// call, though the node writes a keepalive each time the clock is moved by its interval: every branch is held, so the call is never
/// decided. The outer bound is the failure bound of a helper that does not stall.
#[tokio::test(flavor = "multi_thread")]
async fn a_broadcast_nothing_decides_fails_the_wait_for_its_final_frame_at_the_bound_of_the_wait()
-> Test {
    let schedule = schedule_of(&mut Chaos::seeded(COLLECT_SEEDS[0]));
    let plan = all();
    let (cluster, responders) = serving_groups(schedule, plan.op).await?;
    let [killed_script, first_script, second_script] = &plan.scripts;
    let notice = Behaviour::by_group(
        "collect-undecided",
        &[
            (group_name(schedule.killed), killed_script),
            (group_name(schedule.survivors().0), first_script),
            (group_name(schedule.survivors().1), second_script),
        ],
    );
    let (_client, mut stream, _call_id) = sent(&cluster, schedule, plan.op, &notice).await?;
    for responder in &responders {
        responder
            .event("the branch starting", &format!("started {notice}"), GRACE)
            .await?;
    }

    let keepalives = async {
        let mut generation = 0;
        for _ in 0..KEEPALIVES {
            generation = cluster
                .until_asleep_after(schedule.caller_node, KEEPALIVE_LABEL, generation)
                .await?;
            cluster.advance_clock(cluster.keepalive_interval()).await?;
        }
        Ok::<_, Box<dyn std::error::Error>>(())
    };
    let (waited, moved) = tokio::join!(
        bounded(
            "the helper failing",
            GRACE * 3,
            broadcast_final_within(&mut stream, GRACE),
        ),
        keepalives
    );
    moved?;
    let waited = waited?;
    let stalled = waited
        .err()
        .ok_or("a Broadcast nothing decides answered with a Final frame")?;
    assert_eq!(
        stalled.downcast_ref::<Stalled>(),
        Some(&Stalled {
            what: "the Final frame of a Broadcast",
            within: GRACE,
        })
    );
    Ok(())
}

macro_rules! cases {
    ($module:ident, $run:ident) => {
        mod $module {
            use super::*;

            macro_rules! case {
                ($name:ident, $index:expr, $seed:expr) => {
                    seed_case!(COLLECT_SEEDS, $name, $index, $seed, $run);
                };
            }

            case!(seed_1, 0, 1);
            case!(seed_3, 1, 3);
            case!(seed_32, 2, 32);
            case!(seed_9, 3, 9);
        }
    };
}

async fn all_with_a_group_killed(case: usize) -> Test {
    run(case, all).await
}

async fn first_ok_answered(case: usize) -> Test {
    run(case, first_ok_answered_by_a_survivor).await
}

async fn first_ok_failed(case: usize) -> Test {
    run(case, first_ok_with_only_failures_left).await
}

async fn quorum_reached(case: usize) -> Test {
    run(case, quorum_reached_by_the_survivors).await
}

async fn quorum_unreachable(case: usize) -> Test {
    run(case, quorum_out_of_reach_at_once).await
}

async fn quorum_open(case: usize) -> Test {
    run(case, quorum_open_for_the_dead_branch).await
}

cases!(
    all_ends_incomplete_when_the_dead_branch_ends,
    all_with_a_group_killed
);
cases!(
    first_ok_is_ok_at_once_and_cancels_the_dead_branch,
    first_ok_answered
);
cases!(
    first_ok_is_incomplete_when_the_dead_branch_ends_with_no_ok,
    first_ok_failed
);
cases!(
    quorum_is_ok_at_once_and_cancels_the_dead_branch,
    quorum_reached
);
cases!(
    quorum_is_incomplete_at_once_when_it_is_out_of_reach_and_cancels_the_dead_branch,
    quorum_unreachable
);
cases!(
    quorum_stays_open_for_the_dead_branch_and_is_incomplete_when_its_lease_ends,
    quorum_open
);
cases!(all_at_least_once_redelivers_the_dead_branch, redelivered);

#[test]
fn the_committed_seeds_cover_every_group_every_node_hit_every_caller_position_and_a_standby_elsewhere()
 {
    let schedules: Vec<Schedule> = COLLECT_SEEDS
        .iter()
        .map(|seed| schedule_of(&mut Chaos::seeded(*seed)))
        .collect();
    for group in 0..GROUPS.len() {
        assert!(schedules.iter().any(|s| s.killed == group), "group {group}");
    }
    for node in 0..NODES {
        assert!(
            schedules.iter().any(|s| s.node_hit() == node),
            "node {node} hit"
        );
        assert!(
            schedules.iter().any(|s| s.caller_node == node),
            "caller on node {node}"
        );
    }
    assert!(
        schedules.iter().any(|s| s.caller_node == s.node_hit()),
        "a caller on the node of the dead group"
    );
    assert!(
        schedules.iter().any(|s| {
            s.caller_node != s.node_hit()
                && (0..GROUPS.len()).any(|group| s.node_of_group(group) == s.caller_node)
        }),
        "a caller on the node of a surviving group"
    );
    assert!(
        schedules
            .iter()
            .any(|s| (0..GROUPS.len()).all(|group| s.node_of_group(group) != s.caller_node)),
        "a caller on a node with no responder"
    );
    assert!(
        schedules.iter().any(|s| s.standby_node != s.node_hit()),
        "a standby on another node than the dead responder's"
    );
}
