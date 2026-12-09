//! A quota in local mode keeps the cluster inside the bound the spec states for it under a storm of three times
//! the quota's budget sent together through three nodes, whichever node is killed before or after the storm.
//!
//! Each node enforces its own share of the quota, `limit / N` with N the live node count it read, and a node's
//! memory holds the state. The scenarios pick a concurrency limit whose share is the same for two nodes and for
//! three (four slots: two each), so that what the cluster admits is exact whatever count the nodes read; the
//! rate burst divides differently by two and by three, so the scenario asserts the bound the spec states and
//! that every live node admitted at least its one.

use ostrel_e2e::chaos::{Chaos, REPLAY_VAR, SEEDS, seed_of_case};
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::config_options::ConfigOptions;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_proto::identifiers::CallId;
use ostrel_proto::ostrel::gateway::v1::CallState as WireState;
use ostrel_sdk::{Attachment, Call, CallHandle, Client, Completion, Executed, OutcomeCode};
use tokio::task::JoinSet;

use crate::quotas::{CALL_TIMEOUT, MOVE, SLOW_RATE, quota_options, rate_quota, slots_quota};
use crate::support::{Test, cluster_with, failed, move_call, recorded};

const NODES: usize = 3;
/// The concurrency limit: a share of two on two nodes and on three.
const SLOTS: usize = 4;
const SLOTS_PER_NODE: usize = 2;
/// The burst of the rate quota: a share of one on three nodes and of two on two.
const BURST: usize = 4;
const STORM: usize = 3 * SLOTS;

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
    let mut chaos = Chaos::seeded(seed_of_case(case, replay.as_deref())?);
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

/// What a call that was not admitted ended with.
type Refusal = (OutcomeCode, Executed);

const THROTTLED: Refusal = (OutcomeCode::Throttled, Executed::No);

enum Answer {
    Admitted(CallHandle),
    Refused(Refusal),
    Unexpected(String),
}

/// Sends every call at once, each through the caller at its position modulo the callers, and answers once every
/// one of them has an answer: admitted (accepted and running) or refused.
async fn storm(
    callers: &[Client],
    calls: Vec<Call>,
) -> Result<Vec<Answer>, Box<dyn std::error::Error>> {
    let mut sent = JoinSet::new();
    for (position, call) in calls.into_iter().enumerate() {
        let caller = callers
            .get(position % callers.len())
            .ok_or("no caller")?
            .clone();
        sent.spawn(async move {
            match caller.start(call).await {
                Ok(Attachment::Running(handle)) => Answer::Admitted(handle),
                Ok(Attachment::Ended(Completion::Response(_))) => {
                    Answer::Refused((OutcomeCode::Ok, Executed::Yes))
                }
                Ok(Attachment::Ended(Completion::Failed(failure))) | Err(failure) => {
                    Answer::Refused((failure.code(), failure.executed()))
                }
                Ok(Attachment::Ended(declared @ Completion::Declared(_))) => {
                    Answer::Unexpected(format!("{declared:?}"))
                }
            }
        });
    }
    let mut answers = Vec::new();
    while let Some(answered) =
        bounded("a call of the storm answering", GRACE * 3, sent.join_next()).await?
    {
        match answered? {
            Answer::Unexpected(seen) => {
                return Err(format!("a call of the storm answered {seen}").into());
            }
            admitted_or_refused @ (Answer::Admitted(_) | Answer::Refused(_)) => {
                answers.push(admitted_or_refused);
            }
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
    let mut refused = Vec::new();
    for answer in answers {
        match answer {
            Answer::Admitted(handle) => admitted.push(handle),
            Answer::Refused(refusal) => refused.push(refusal),
            Answer::Unexpected(seen) => return Err(seen.into()),
        }
    }
    let admitted_by_the_bound = schedule.live_nodes_in_the_storm() * SLOTS_PER_NODE;
    assert_eq!(admitted.len(), admitted_by_the_bound, "the calls admitted");
    assert_eq!(
        refused,
        vec![THROTTLED; STORM - admitted_by_the_bound],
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
    assert!(
        more.iter()
            .all(|answer| matches!(answer, Answer::Refused(refusal) if *refusal == THROTTLED)),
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
        matches!(freed.as_slice(), [Answer::Admitted(_)]),
        "the slot of an ended call is free"
    );
    Ok(())
}

async fn rate(case: usize) -> Test {
    let (schedule, chaos) = seeded(case)?;
    play_rate(schedule)
        .await
        .map_err(|failed| format!("{failed}; {} => {schedule:?}", chaos.schedule()).into())
}

/// The burst is divided by the nodes the storm reaches, so the cluster admits at most the burst and each live
/// node admits at least its one call; every other call of the storm is `THROTTLED`, and the survivor, whose
/// share is spent, throttles a later call.
async fn play_rate(schedule: Schedule) -> Test {
    let mut cluster = cluster_with(quota_options(
        NODES,
        &rate_quota("move-rate", MOVE, SLOW_RATE, u32::try_from(BURST)?, "local"),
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
    let mut ended = Vec::new();
    for answer in answers {
        match answer {
            Answer::Admitted(handle) => {
                let completion =
                    bounded("an admitted call ending", GRACE * 3, handle.result()).await?;
                ended.push(match completion {
                    Completion::Response(_) => (OutcomeCode::Ok, Executed::Yes),
                    other @ (Completion::Declared(_) | Completion::Failed(_)) => {
                        let failure = failed(other)?;
                        (failure.code(), failure.executed())
                    }
                });
            }
            Answer::Refused(refusal) => ended.push(refusal),
            Answer::Unexpected(seen) => return Err(seen.into()),
        }
    }
    let ok = (OutcomeCode::Ok, Executed::Yes);
    let admitted = ended.iter().filter(|end| **end == ok).count();
    let throttled = ended.iter().filter(|end| **end == THROTTLED).count();
    assert_eq!(admitted + throttled, STORM, "{ended:?}");
    assert!(
        admitted <= BURST,
        "the cluster admitted {admitted}, more than the burst of {BURST}"
    );
    assert!(
        admitted >= schedule.live_nodes_in_the_storm(),
        "a live node admitted nothing: {admitted} admitted by {} nodes",
        schedule.live_nodes_in_the_storm()
    );

    if schedule.when == When::AfterTheStorm {
        kill(&mut cluster, schedule.victim).await?;
    }
    let survivor = cluster.client(schedule.survivor()).await?;
    let later = move_call(&Behaviour::Answer, "rate-later", CALL_TIMEOUT)?;
    let later = storm(std::slice::from_ref(&survivor), vec![later]).await?;
    assert!(
        matches!(later.as_slice(), [Answer::Refused(refusal)] if *refusal == THROTTLED),
        "the survivor admitted a call although its share was spent"
    );
    Ok(())
}

macro_rules! cases {
    ($module:ident, $run:ident) => {
        mod $module {
            use super::*;

            macro_rules! case {
                ($name:ident, $index:expr, $seed:expr) => {
                    const _: () =
                        assert!(SEEDS[$index] == $seed, "the case is named after its seed");

                    #[tokio::test(flavor = "multi_thread")]
                    async fn $name() -> Test {
                        $run($index).await
                    }
                };
            }

            case!(seed_1, 0, 1);
            case!(seed_2, 1, 2);
            case!(seed_3, 2, 3);
            case!(seed_4, 3, 4);
            case!(seed_5, 4, 5);
            case!(seed_6, 5, 6);
            case!(seed_7, 6, 7);
            case!(seed_23, 7, 23);
        }
    };
}

cases!(concurrency_slots, concurrency);
cases!(call_rate, rate);

#[test]
fn the_committed_seeds_kill_each_node_before_and_after_the_storm() {
    let schedules: Vec<Schedule> = SEEDS
        .iter()
        .map(|seed| schedule_of(&mut Chaos::seeded(*seed)))
        .collect();
    for victim in 0..NODES {
        assert!(
            schedules.iter().any(|s| s.victim == victim),
            "node {victim}"
        );
    }
    for when in [When::BeforeTheStorm, When::AfterTheStorm] {
        assert!(schedules.iter().any(|s| s.when == when), "{when:?}");
    }
}

const _: () =
    assert!(SLOTS.div_ceil(NODES) == SLOTS_PER_NODE && SLOTS.div_ceil(NODES - 1) == SLOTS_PER_NODE);
