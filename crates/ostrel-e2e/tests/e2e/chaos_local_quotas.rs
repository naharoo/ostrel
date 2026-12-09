//! A quota in local mode keeps the cluster inside the bound the spec states for it under a storm of three times
//! the quota's budget sent together through three nodes, whichever node is killed before or after the storm.
//!
//! Each node enforces its own share of the quota, `limit / N` with N the live node count it read, and a node's
//! memory holds the state. The clock of a cluster stands still between advances, so a node killed before the
//! storm is still counted live and every node reads N = 3: the share of the rate burst of four is one, and the
//! cluster admits exactly one call per node that ran the storm. The concurrency limit is chosen so that its share
//! is the same for two nodes and for three (four slots: two each). A count that is too low, as nodes join or
//! restart, is not drawn.

use ostrel_e2e::chaos::{Chaos, REPLAY_VAR, seed_of_case};
use std::time::Duration;

use ostrel_backend::types::SweepKind;
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::node_records::node_id_of;
use ostrel_e2e::retry_wait::Wait;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::CallState as WireState;
use ostrel_sdk::{Attachment, Call, CallHandle, Client, Completion, Executed, OutcomeCode};
use tokio::task::JoinSet;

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
    let replay = std::env::var(REPLAY_VAR).ok();
    let seed = match replay.as_deref() {
        Some(_) => seed_of_case(case, replay.as_deref())?,
        None => *LOCAL_QUOTA_SEEDS
            .get(case)
            .ok_or("the case has no committed seed")?,
    };
    let mut chaos = Chaos::seeded(seed);
    Ok((schedule_of(&mut chaos), chaos))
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

async fn kill(cluster: &mut Cluster, victim: usize) -> Test {
    cluster
        .nodes
        .get_mut(victim)
        .ok_or("the victim is no node")?
        .kill()
        .await?;
    Ok(())
}

/// What a call that was not admitted ended with: code, what was executed, detail code and `retry_after`.
type Refusal = (OutcomeCode, Executed, String, Option<Duration>);

enum Answer {
    Admitted(CallHandle),
    Refused(Refusal),
    Unexpected(String),
}

/// How a refusal is read against `whole`, the wait it was spent for.
fn read(cluster: &Cluster, refusal: Refusal, whole: Duration) -> Ended {
    let (code, executed, detail, retry_after) = refusal;
    (
        code,
        executed,
        detail,
        Wait::of(retry_after, whole, cluster.since_ready.ran()),
    )
}

/// Sends every call at once, each through the caller at its position modulo the callers, and answers once every
/// one of them has an answer: the position of its caller and admitted (accepted and running) or refused.
async fn storm(
    callers: &[Client],
    calls: Vec<Call>,
) -> Result<Vec<(usize, Answer)>, Box<dyn std::error::Error>> {
    let mut sent = JoinSet::new();
    for (position, call) in calls.into_iter().enumerate() {
        let at = position % callers.len();
        let caller = callers.get(at).ok_or("no caller")?.clone();
        sent.spawn(async move {
            let answer = match caller.start(call).await {
                Ok(Attachment::Running(handle)) => Answer::Admitted(handle),
                Ok(Attachment::Ended(Completion::Response(_))) => {
                    Answer::Refused((OutcomeCode::Ok, Executed::Yes, String::new(), None))
                }
                Ok(Attachment::Ended(Completion::Failed(failure))) | Err(failure) => {
                    Answer::Refused((
                        failure.code(),
                        failure.executed(),
                        failure.detail_code().to_owned(),
                        failure.retry_after(),
                    ))
                }
                Ok(Attachment::Ended(declared @ Completion::Declared(_))) => {
                    Answer::Unexpected(format!("{declared:?}"))
                }
            };
            (at, answer)
        });
    }
    let mut answers = Vec::new();
    while let Some(answered) =
        bounded("a call of the storm answering", GRACE * 3, sent.join_next()).await?
    {
        match answered? {
            (_, Answer::Unexpected(seen)) => {
                return Err(format!("a call of the storm answered {seen}").into());
            }
            answer @ (_, Answer::Admitted(_) | Answer::Refused(_)) => answers.push(answer),
        }
    }
    Ok(answers)
}

fn held_call(tag: &str) -> Result<Call, Box<dyn std::error::Error>> {
    move_call(&Behaviour::Gate("held".to_owned()), tag, CALL_TIMEOUT)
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
    let probe = callers.first().ok_or("no caller")?.clone();
    cluster.until_serving(&probe).await?;
    if schedule.when == When::BeforeTheStorm {
        kill(&mut cluster, schedule.victim).await?;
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
            Answer::Refused(refusal) => refused.push(read(&cluster, refusal, Duration::ZERO)),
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
        kill(&mut cluster, schedule.victim).await?;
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
            Answer::Refused(refusal) => read(&cluster, refusal, Duration::ZERO),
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
    let _responder = cluster.responder(schedule.survivor(), "warehouse", 16)?;
    let callers = live_callers(&cluster, schedule).await?;
    let probe = callers.first().ok_or("no caller")?.clone();
    cluster.until_serving(&probe).await?;
    if schedule.when == When::BeforeTheStorm {
        kill(&mut cluster, schedule.victim).await?;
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
                ended.push((
                    caller,
                    ended_as(&cluster, completion, token_of_a_share(NODES))?,
                ));
            }
            Answer::Refused(refusal) => {
                ended.push((caller, read(&cluster, refusal, token_of_a_share(NODES))));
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
        kill(&mut cluster, schedule.victim).await?;
    }
    let mut survivors = Vec::new();
    for node in (0..NODES).filter(|node| *node != schedule.victim) {
        survivors
            .push(node_id_of(&cluster.node(node).metrics().await?).ok_or("a node names no id")?);
    }
    survivors.sort();
    cluster.advance_clock(PAST_THE_NODE_LEASE).await?;
    until("the dead node's record gone", GRACE, || async {
        let mut records = cluster.redis.node_ids().await.ok()?;
        records.sort();
        (records == survivors).then_some(())
    })
    .await?;
    cluster.until_sweeps_passed(SweepKind::Nodes).await?;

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
            Some(retry_after_of_the_survivor(burst))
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
fn retry_after_of_the_survivor(burst: usize) -> Duration {
    let share_burst = u32::try_from((burst / (NODES - 1)).max(1)).unwrap_or(u32::MAX);
    token_of_a_share(NODES)
        .saturating_sub(PAST_THE_NODE_LEASE)
        .saturating_sub(token_of_a_share(NODES - 1) * (share_burst - 1))
}

macro_rules! cases {
    ($module:ident, $run:ident) => {
        mod $module {
            use super::*;

            macro_rules! case {
                ($name:ident, $index:expr, $seed:expr) => {
                    const _: () = assert!(
                        LOCAL_QUOTA_SEEDS[$index] == $seed,
                        "the case is named after its seed"
                    );

                    #[tokio::test(flavor = "multi_thread")]
                    async fn $name() -> Test {
                        $run($index).await
                    }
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

const _: () =
    assert!(SLOTS.div_ceil(NODES) == SLOTS_PER_NODE && SLOTS.div_ceil(NODES - 1) == SLOTS_PER_NODE);
const _: () = assert!(BURST / NODES == 1 && SMALL_BURST < NODES);
