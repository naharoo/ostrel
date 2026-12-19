//! A quota in local mode keeps the cluster inside the bound the spec states for it under a storm of three times
//! the quota's budget sent together through three nodes, whichever node is killed before or after the storm.
//!
//! Each node enforces its own share of the quota, `limit / N` with N the live node count it read, and a node's
//! memory holds the state. The clock of a cluster stands still between advances, so a node killed before the
//! storm is still counted live and every node reads N = 3: the share of the rate burst of four is one, and the
//! cluster admits exactly one call per node that ran the storm. The concurrency limit is chosen so that its share
//! is the same for two nodes and for three (four slots: two each). A count that is too low is drawn as a node joins
//! (the nodes that were there admit the share of the count they hold until it is read again) and as a node restarts
//! inside the storm.

use ostrel_core::armed_waits::NODE_LEASE_HEARTBEAT_LABEL;
use ostrel_e2e::chaos::Chaos;
use std::time::Duration;

use ostrel_backend::types::SweepKind;
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_records::node_id_of;
use ostrel_e2e::retry_wait::Wait;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::CallState as WireState;
use ostrel_sdk::{CallHandle, Client, Executed, OutcomeCode};

use crate::chaos_support::{
    Answer, Refusal, held_call, kill_node, seed_case, seeded_schedule, storm, until_completed,
};
use crate::quotas::{
    CALL_TIMEOUT, Ended, MOVE, SLOW_RATE, ended_as, ok, quota_options, rate_quota, slots_quota,
    throttled,
};
use crate::support::{Test, cluster_with, move_call, recorded};

const NODES: usize = 3;
/// The concurrency limit: a share of two on two nodes and on three.
const SLOTS: usize = 4;
const SLOTS_PER_NODE: usize = 2;
/// The burst of the rate quota: a share of one on three nodes and of two on two.
const BURST: usize = 4;
/// A burst below the node count: the share is one on every node, so the cluster admits as many as it has nodes.
const SMALL_BURST: usize = 2;
const STORM: usize = 3 * SLOTS;
/// Past the lease of a node (a quarter of a minute) and the refresh of the live node count (ten seconds), far
/// short of the two hours of a registration's lease.
const PAST_THE_NODE_LEASE: Duration = Duration::from_secs(60);

/// One seed for each pair of victim and moment: six, so that every pair runs in every family.
const LOCAL_QUOTA_SEEDS: [u64; 6] = [1, 2, 3, 5, 7, 8];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum When {
    BeforeTheStorm,
    AfterTheStorm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Schedule {
    victim: usize,
    when: When,
}

fn schedule_of(chaos: &mut Chaos) -> Schedule {
    let victim = chaos.which_of("victim", [0_usize, 1, 2]);
    let when = chaos.at_which_of("kill", [When::BeforeTheStorm, When::AfterTheStorm]);
    Schedule { victim, when }
}

impl Schedule {
    fn survivor(&self) -> usize {
        (self.victim + 1) % NODES
    }

    fn live_nodes_in_the_storm(&self) -> usize {
        match self.when {
            When::BeforeTheStorm => NODES - 1,
            When::AfterTheStorm => NODES,
        }
    }
}

fn seeded(case: usize) -> Result<(Schedule, Chaos), Box<dyn std::error::Error>> {
    seeded_schedule(case, &LOCAL_QUOTA_SEEDS, schedule_of)
}

async fn live_callers(
    cluster: &Cluster,
    schedule: Schedule,
) -> Result<Vec<Client>, Box<dyn std::error::Error>> {
    let mut callers = Vec::new();
    for node in 0..NODES {
        if schedule.when == When::AfterTheStorm || node != schedule.victim {
            callers.push(cluster.client(node).await?);
        }
    }
    Ok(callers)
}

/// How a refusal is read against `whole`, the wait it was spent for.
fn read(refusal: Refusal, whole: Duration) -> Ended {
    let (code, executed, detail, retry_after) = refusal;
    (code, executed, detail, Wait::of(retry_after, whole))
}

fn local_slots(limit: usize) -> Result<String, Box<dyn std::error::Error>> {
    Ok(format!(
        "{}    mode: local\n",
        slots_quota("move-slots", MOVE, u32::try_from(limit)?)
    ))
}

async fn concurrency(case: usize) -> Test {
    let (schedule, chaos) = seeded(case)?;
    play_concurrency(schedule)
        .await
        .map_err(|failed| format!("{failed}; {} => {schedule:?}", chaos.schedule()).into())
}

/// Every live node admits its share of two and refuses the rest, so the cluster holds exactly two per node that
/// ran the storm: four where one node was dead before it, six where it died after, which is the limit plus what
/// rounding the share up adds. The killed node's slots are held by no one any more, and the survivors' shares
/// stay full until their calls end.
async fn play_concurrency(schedule: Schedule) -> Test {
    let mut cluster = cluster_with(quota_options(
        NODES,
        &local_slots(SLOTS)?,
        ConfigOptions::default(),
    ))
    .await?;
    let mut responder = cluster.responder(schedule.survivor(), "warehouse", 16)?;
    let callers = live_callers(&cluster, schedule).await?;
    responder.until_ready(GRACE).await?;
    if schedule.when == When::BeforeTheStorm {
        kill_node(&mut cluster, schedule.victim).await?;
    }
    let calls = (0..STORM)
        .map(|number| held_call(&format!("slot-{number}")))
        .collect::<Result<Vec<_>, _>>()?;

    let answers = storm(&callers, calls).await?;
    let mut admitted = Vec::new();
    let mut admitted_per_caller = vec![0_usize; callers.len()];
    let mut refused = Vec::new();
    for (caller, answer) in answers {
        match answer {
            Answer::Admitted(handle) => {
                admitted.push(handle);
                if let Some(count) = admitted_per_caller.get_mut(caller) {
                    *count += 1;
                }
            }
            Answer::Refused(refusal) => refused.push(read(refusal, Duration::ZERO)),
            Answer::Unexpected(seen) => return Err(seen.into()),
        }
    }
    let admitted_by_the_bound = schedule.live_nodes_in_the_storm() * SLOTS_PER_NODE;
    assert_eq!(admitted.len(), admitted_by_the_bound, "the calls admitted");
    assert_eq!(
        admitted_per_caller,
        vec![SLOTS_PER_NODE; callers.len()],
        "the calls each node admitted"
    );
    assert_eq!(
        refused,
        vec![throttled(Wait::Zero); STORM - admitted_by_the_bound],
        "the calls refused"
    );

    if schedule.when == When::AfterTheStorm {
        kill_node(&mut cluster, schedule.victim).await?;
    }
    let survivor = cluster.client(schedule.survivor()).await?;
    let more = storm(
        std::slice::from_ref(&survivor),
        vec![held_call("more-0")?, held_call("more-1")?],
    )
    .await?;
    let more: Vec<Ended> = more
        .into_iter()
        .map(|(_, answer)| match answer {
            Answer::Refused(refusal) => read(refusal, Duration::ZERO),
            Answer::Admitted(_) | Answer::Unexpected(_) => ok(),
        })
        .collect();
    assert_eq!(
        more,
        vec![throttled(Wait::Zero); 2],
        "a node admitted a call although its share was held"
    );

    responder.release("held").await?;
    let ids: Vec<CallId> = admitted.iter().map(CallHandle::call_id).collect();
    for id in ids {
        until(
            "an admitted call completed in the Backend",
            GRACE * 3,
            || async {
                let status = recorded(&cluster, schedule.survivor(), id).await.ok()?;
                (status.state() == WireState::Completed).then_some(())
            },
        )
        .await?;
    }
    let freed = storm(
        std::slice::from_ref(&survivor),
        vec![move_call(
            &Behaviour::Answer,
            "after-the-end",
            CALL_TIMEOUT,
        )?],
    )
    .await?;
    assert!(
        matches!(freed.as_slice(), [(_, Answer::Admitted(_))]),
        "the slot of an ended call is free"
    );
    Ok(())
}

async fn rate(case: usize) -> Test {
    let (schedule, chaos) = seeded(case)?;
    play_rate(schedule, BURST)
        .await
        .map_err(|failed| format!("{failed}; {} => {schedule:?}", chaos.schedule()).into())
}

async fn rate_below_the_nodes(case: usize) -> Test {
    let (schedule, chaos) = seeded(case)?;
    play_rate(schedule, SMALL_BURST)
        .await
        .map_err(|failed| format!("{failed}; {} => {schedule:?}", chaos.schedule()).into())
}

/// How long a token of a share of the rate takes when the share is read of `nodes` nodes.
fn token_of_a_share(nodes: usize) -> Duration {
    Duration::from_secs_f64(f64::from(u32::try_from(nodes).unwrap_or(u32::MAX)) / SLOW_RATE)
}

/// Every node reads three live nodes, the killed one still counted, so each node that ran the storm admits
/// exactly its share of one, whatever the burst is above two: the calls of the storm of each caller node are one
/// `OK` and the rest `THROTTLED`: a burst of two admits three calls on three nodes. Once the dead node's record is gone and the count was read again, the share of each survivor is the burst divided by
/// two, and the survivor throttles with the wait that share implies.
async fn play_rate(schedule: Schedule, burst: usize) -> Test {
    let mut cluster = cluster_with(quota_options(
        NODES,
        &rate_quota("move-rate", MOVE, SLOW_RATE, u32::try_from(burst)?, "local"),
        ConfigOptions::default(),
    ))
    .await?;
    let responder = cluster.responder(schedule.survivor(), "warehouse", 16)?;
    let callers = live_callers(&cluster, schedule).await?;
    responder.until_ready(GRACE).await?;
    if schedule.when == When::BeforeTheStorm {
        kill_node(&mut cluster, schedule.victim).await?;
    }
    let calls = (0..STORM)
        .map(|number| move_call(&Behaviour::Answer, &format!("rate-{number}"), CALL_TIMEOUT))
        .collect::<Result<Vec<_>, _>>()?;

    let answers = storm(&callers, calls).await?;
    let mut ended: Vec<(usize, Ended)> = Vec::new();
    for (caller, answer) in answers {
        match answer {
            Answer::Admitted(handle) => {
                let completion =
                    bounded("an admitted call ending", GRACE * 3, handle.result()).await?;
                ended.push((caller, ended_as(completion, token_of_a_share(NODES))?));
            }
            Answer::Refused(refusal) => {
                ended.push((caller, read(refusal, token_of_a_share(NODES))));
            }
            Answer::Unexpected(seen) => return Err(seen.into()),
        }
    }
    let throttled_by_the_share = throttled(Wait::Whole);
    for caller in 0..callers.len() {
        let of_the_caller: Vec<&Ended> = ended
            .iter()
            .filter(|(at, _)| *at == caller)
            .map(|(_, end)| end)
            .collect();
        assert_eq!(
            of_the_caller.iter().filter(|end| ***end == ok()).count(),
            1,
            "the calls the node of caller {caller} admitted: {ended:?}"
        );
        assert_eq!(
            of_the_caller
                .iter()
                .filter(|end| ***end == throttled_by_the_share)
                .count(),
            STORM / callers.len() - 1,
            "the calls the node of caller {caller} throttled: {ended:?}"
        );
    }

    if schedule.when == When::AfterTheStorm {
        kill_node(&mut cluster, schedule.victim).await?;
    }
    let mut survivors = Vec::new();
    for node in (0..NODES).filter(|node| *node != schedule.victim) {
        survivors
            .push(node_id_of(&cluster.node(node).metrics().await?).ok_or("a node names no id")?);
    }
    survivors.sort();
    cluster
        .advance_clock_past_a_node_lease(PAST_THE_NODE_LEASE)
        .await?;
    until("the dead node's record gone", GRACE, || async {
        let mut records = cluster.redis.node_ids().await.ok()?;
        records.sort();
        (records == survivors).then_some(())
    })
    .await?;
    let before_the_sweeps = cluster.clock_now()?;
    cluster.until_sweeps_passed(SweepKind::Nodes).await?;
    let swept_by = Duration::from_micros(u64::try_from(
        cluster.clock_now()?.unix_micros() - before_the_sweeps.unix_micros(),
    )?);

    let survivor = cluster.client(schedule.survivor()).await?;
    let later = move_call(&Behaviour::Answer, "rate-later", CALL_TIMEOUT)?;
    let later = storm(std::slice::from_ref(&survivor), vec![later]).await?;
    let [(_, Answer::Refused(refusal))] = later.as_slice() else {
        return Err("the survivor admitted a call although its share was spent".into());
    };
    assert_eq!(
        *refusal,
        (
            OutcomeCode::Throttled,
            Executed::No,
            String::new(),
            Some(retry_after_of_the_survivor(burst, swept_by))
        ),
        "the survivor's wait, which reads two live nodes only if it counted them again"
    );
    Ok(())
}

/// The wait a survivor is told once the clock has moved past the node lease. Its token was taken at the interval
/// of a share of three nodes, which the moved clock has run down by `PAST_THE_NODE_LEASE`; the burst of its share
/// of two nodes lets it spend ahead by what that burst holds beyond one token, at the interval of two nodes. A
/// survivor that had not counted again would be told the interval of three, less the move, with no burst to
/// spend ahead.
fn retry_after_of_the_survivor(burst: usize, swept_by: Duration) -> Duration {
    let share_burst = u32::try_from((burst / (NODES - 1)).max(1)).unwrap_or(u32::MAX);
    token_of_a_share(NODES)
        .saturating_sub(PAST_THE_NODE_LEASE)
        .saturating_sub(swept_by)
        .saturating_sub(token_of_a_share(NODES - 1) * (share_burst - 1))
}

macro_rules! cases {
    ($module:ident, $run:ident) => {
        mod $module {
            use super::*;

            macro_rules! case {
                ($name:ident, $index:expr, $seed:expr) => {
                    seed_case!(LOCAL_QUOTA_SEEDS, $name, $index, $seed, $run);
                };
            }

            case!(seed_1, 0, 1);
            case!(seed_2, 1, 2);
            case!(seed_3, 2, 3);
            case!(seed_5, 3, 5);
            case!(seed_7, 4, 7);
            case!(seed_8, 5, 8);
        }
    };
}

cases!(concurrency_slots, concurrency);
cases!(call_rate, rate);
cases!(call_rate_with_a_burst_below_the_nodes, rate_below_the_nodes);

#[test]
fn the_committed_seeds_kill_each_node_before_and_after_the_storm_in_every_combination() {
    let schedules: Vec<Schedule> = LOCAL_QUOTA_SEEDS
        .iter()
        .map(|seed| schedule_of(&mut Chaos::seeded(*seed)))
        .collect();
    for victim in 0..NODES {
        for when in [When::BeforeTheStorm, When::AfterTheStorm] {
            assert!(
                schedules
                    .iter()
                    .any(|s| s.victim == victim && s.when == when),
                "node {victim} killed {when:?}"
            );
        }
    }
}

/// A node that restarts has no memory of the slots its previous process held, and counts the dead process's
/// record beside its own, so it reads three live nodes at least: its share is two again, and the cluster holds
/// two more calls than the limit says, which is the looseness of the local mode.
#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_node_admits_its_share_again_whatever_its_previous_process_still_holds() -> Test
{
    const RESTARTED: usize = 1;
    let mut cluster = cluster_with(quota_options(
        2,
        &local_slots(SLOTS)?,
        ConfigOptions::default(),
    ))
    .await?;
    let mut responder = cluster.responder(0, "warehouse", 16)?;
    responder.until_ready(GRACE).await?;

    let before = cluster.client(RESTARTED).await?;
    let held = (0..SLOTS)
        .map(|number| held_call(&format!("before-{number}")))
        .collect::<Result<Vec<_>, _>>()?;
    let answers = storm(std::slice::from_ref(&before), held).await?;
    let admitted_before = answers
        .iter()
        .filter(|(_, answer)| matches!(answer, Answer::Admitted(_)))
        .count();
    assert_eq!(
        admitted_before, SLOTS_PER_NODE,
        "the calls the node admitted before it died"
    );

    kill_node(&mut cluster, RESTARTED).await?;
    cluster.restart_killed_node(RESTARTED).await?;
    let after = cluster.client(RESTARTED).await?;
    let held = (0..SLOTS)
        .map(|number| held_call(&format!("after-{number}")))
        .collect::<Result<Vec<_>, _>>()?;
    let answers = storm(std::slice::from_ref(&after), held).await?;
    let mut admitted = 0_usize;
    let mut refused = Vec::new();
    for (_, answer) in answers {
        match answer {
            Answer::Admitted(_) => admitted += 1,
            Answer::Refused(refusal) => refused.push(read(refusal, Duration::ZERO)),
            Answer::Unexpected(seen) => return Err(seen.into()),
        }
    }

    assert_eq!(
        admitted, SLOTS_PER_NODE,
        "the calls the restarted node admitted"
    );
    assert_eq!(
        refused,
        vec![throttled(Wait::Zero); SLOTS - SLOTS_PER_NODE],
        "the calls the restarted node refused"
    );
    responder.release("held").await?;
    Ok(())
}

macro_rules! cases_of {
    ($module:ident, $seeds:ident, $run:ident, [$(($name:ident, $index:expr, $seed:expr)),+ $(,)?]) => {
        mod $module {
            use super::*;

            $(seed_case!($seeds, $name, $index, $seed, $run);)+
        }
    };
}

/// A concurrency limit whose share differs with the node count: three on two nodes, two on three.
const JOINING_SLOTS: usize = 6;
const SLOTS_ON_TWO_NODES: usize = 3;
const SLOTS_ON_THREE_NODES: usize = 2;
/// Four calls through each of three nodes.
const JOIN_STORM: usize = 12;
/// A little past the refresh of the live node count, short of the node lease.
const PAST_THE_COUNT_REFRESH: Duration = Duration::from_secs(11);

const JOIN_SEEDS: [u64; 4] = [1, 2, 3, 4];

/// Whether the nodes that were there before a node joined read the count of live nodes again before the storm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Count {
    Stale,
    ReadAgain,
}

fn join_of(chaos: &mut Chaos) -> Count {
    chaos.at_which_of("join", [Count::Stale, Count::ReadAgain])
}

/// What a storm came to: the calls each caller had admitted, the handles of those, and how many were refused.
struct Tally {
    admitted: Vec<usize>,
    held: Vec<CallHandle>,
    refused: usize,
}

/// The tally of the answers of a storm, whose refusals must all be `THROTTLED` with no wait.
fn admitted_per_caller(
    answers: Vec<(usize, Answer)>,
    callers: usize,
) -> Result<Tally, Box<dyn std::error::Error>> {
    let mut admitted = vec![0_usize; callers];
    let mut handles = Vec::new();
    let mut refused = 0_usize;
    for (caller, answer) in answers {
        match answer {
            Answer::Admitted(handle) => {
                if let Some(count) = admitted.get_mut(caller) {
                    *count += 1;
                }
                handles.push(handle);
            }
            Answer::Refused(refusal) => {
                assert_eq!(
                    read(refusal, Duration::ZERO),
                    throttled(Wait::Zero),
                    "a call was refused for another reason"
                );
                refused += 1;
            }
            Answer::Unexpected(seen) => return Err(seen.into()),
        }
    }
    Ok(Tally {
        admitted,
        held: handles,
        refused,
    })
}

async fn join(case: usize) -> Test {
    let (count, chaos) = seeded_schedule(case, &JOIN_SEEDS, join_of)?;
    play_join(count)
        .await
        .map_err(|failed| format!("{failed}; {} => {count:?}", chaos.schedule()).into())
}

/// Two nodes each read two live nodes the first time they enforce the quota. A third node joins. The nodes that were
/// there admit the share of two nodes, three, for as long as the count they read stands; the node that joined reads
/// three and admits two. Once the count they hold is older than its refresh, they read three as well and admit two.
async fn play_join(count: Count) -> Test {
    let mut cluster = cluster_with(quota_options(
        2,
        &local_slots(JOINING_SLOTS)?,
        ConfigOptions::default(),
    ))
    .await?;
    let mut responder = cluster.responder(0, "warehouse", 16)?;
    responder.until_ready(GRACE).await?;
    for node in 0..2 {
        let caller = cluster.client(node).await?;
        let warm = move_call(&Behaviour::Answer, &format!("warm-{node}"), CALL_TIMEOUT)?;
        let Some((_, Answer::Admitted(handle))) = storm(std::slice::from_ref(&caller), vec![warm])
            .await?
            .into_iter()
            .next()
        else {
            return Err("the call that reads the node count was not admitted".into());
        };
        let call_id = handle.call_id();
        bounded("a warm-up call ending", GRACE * 3, handle.result()).await?;
        until_completed(&cluster, node, call_id).await?;
    }

    cluster.spawn_node().await?;
    if count == Count::ReadAgain {
        cluster
            .until_every_node_asleep(NODE_LEASE_HEARTBEAT_LABEL)
            .await?;
        cluster.advance_clock(PAST_THE_COUNT_REFRESH).await?;
    }
    let mut callers = Vec::new();
    for node in 0..3 {
        callers.push(cluster.client(node).await?);
    }
    let calls = (0..JOIN_STORM)
        .map(|number| held_call(&format!("join-{number}")))
        .collect::<Result<Vec<_>, _>>()?;

    let Tally {
        admitted,
        refused,
        held: _held,
    } = admitted_per_caller(storm(&callers, calls).await?, 3)?;

    let expected = match count {
        Count::Stale => vec![SLOTS_ON_TWO_NODES, SLOTS_ON_TWO_NODES, SLOTS_ON_THREE_NODES],
        Count::ReadAgain => vec![SLOTS_ON_THREE_NODES; 3],
    };
    assert_eq!(admitted, expected, "the calls each node admitted");
    assert_eq!(
        refused,
        JOIN_STORM - expected.iter().sum::<usize>(),
        "the calls refused"
    );
    responder.release("held").await?;
    Ok(())
}

cases_of!(
    join_of_a_node,
    JOIN_SEEDS,
    join,
    [
        (seed_1, 0, 1),
        (seed_2, 1, 2),
        (seed_3, 2, 3),
        (seed_4, 3, 4)
    ]
);

#[test]
fn the_committed_join_seeds_draw_a_count_that_stands_and_one_that_is_read_again() {
    let draws: Vec<Count> = JOIN_SEEDS
        .iter()
        .map(|seed| join_of(&mut Chaos::seeded(*seed)))
        .collect();
    for count in [Count::Stale, Count::ReadAgain] {
        assert!(draws.contains(&count), "{count:?} is drawn");
    }
}

/// Calls through each of three nodes in all, four on each.
const CALLS_PER_NODE: usize = SLOTS_PER_NODE * 2;
/// The share of a node that restarted: its previous process's record is counted beside its own, so it reads four.
const SLOTS_AFTER_A_RESTART: usize = SLOTS.div_ceil(NODES + 1);
const RESTART_SEEDS: [u64; 6] = [1, 2, 3, 5, 7, 8];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Restart {
    victim: usize,
    /// The calls each node was sent before the victim was killed and restarted.
    before: usize,
}

fn restart_of(chaos: &mut Chaos) -> Restart {
    let victim = chaos.which_of("victim", [0_usize, 1, 2]);
    let before = chaos.at_which_of("restart after calls", [1_usize, 2, 3]);
    Restart { victim, before }
}

async fn restart(case: usize) -> Test {
    let (schedule, chaos) = seeded_schedule(case, &RESTART_SEEDS, restart_of)?;
    play_restart(schedule)
        .await
        .map_err(|failed| format!("{failed}; {} => {schedule:?}", chaos.schedule()).into())
}

/// A storm of four calls to each of three nodes, of which the first `before` each were sent when the victim was
/// killed and restarted: each node that was not restarted admits its share of two over the whole storm, and the
/// restarted node admits what its first process had admitted and the share its second process reads: one, for it
/// counts its dead process's record and the three live ones.
async fn play_restart(schedule: Restart) -> Test {
    let mut cluster = cluster_with(quota_options(
        NODES,
        &local_slots(SLOTS)?,
        ConfigOptions::default(),
    ))
    .await?;
    let mut responder = cluster.responder((schedule.victim + 1) % NODES, "warehouse", 16)?;
    responder.until_ready(GRACE).await?;
    let mut callers = Vec::new();
    for node in 0..NODES {
        callers.push(cluster.client(node).await?);
    }
    let first = (0..NODES * schedule.before)
        .map(|number| held_call(&format!("first-{number}")))
        .collect::<Result<Vec<_>, _>>()?;
    let first = admitted_per_caller(storm(&callers, first).await?, NODES)?;

    kill_node(&mut cluster, schedule.victim).await?;
    cluster.restart_killed_node(schedule.victim).await?;
    callers.clear();
    for node in 0..NODES {
        callers.push(cluster.client(node).await?);
    }
    let second = (0..NODES * (CALLS_PER_NODE - schedule.before))
        .map(|number| held_call(&format!("second-{number}")))
        .collect::<Result<Vec<_>, _>>()?;
    let second = admitted_per_caller(storm(&callers, second).await?, NODES)?;

    let share_before = schedule.before.min(SLOTS_PER_NODE);
    for node in 0..NODES {
        let first_admitted = first.admitted.get(node).copied();
        let second_admitted = second.admitted.get(node).copied();
        assert_eq!(first_admitted, Some(share_before), "node {node} before");
        let expected_second = if node == schedule.victim {
            (CALLS_PER_NODE - schedule.before).min(SLOTS_AFTER_A_RESTART)
        } else {
            SLOTS_PER_NODE - share_before
        };
        assert_eq!(second_admitted, Some(expected_second), "node {node} after");
    }
    responder.release("held").await?;
    Ok(())
}

cases_of!(
    restart_inside_a_storm,
    RESTART_SEEDS,
    restart,
    [
        (seed_1, 0, 1),
        (seed_2, 1, 2),
        (seed_3, 2, 3),
        (seed_5, 3, 5),
        (seed_7, 4, 7),
        (seed_8, 5, 8)
    ]
);

#[test]
fn the_committed_restart_seeds_restart_every_node_after_each_number_of_calls() {
    let schedules: Vec<Restart> = RESTART_SEEDS
        .iter()
        .map(|seed| restart_of(&mut Chaos::seeded(*seed)))
        .collect();
    for victim in 0..NODES {
        assert!(
            schedules.iter().any(|s| s.victim == victim),
            "node {victim}"
        );
    }
    for before in 1..=3 {
        assert!(
            schedules.iter().any(|s| s.before == before),
            "{before} calls"
        );
    }
}

const _: () =
    assert!(SLOTS.div_ceil(NODES) == SLOTS_PER_NODE && SLOTS.div_ceil(NODES - 1) == SLOTS_PER_NODE);
const _: () = assert!(BURST / NODES == 1 && SMALL_BURST < NODES);
