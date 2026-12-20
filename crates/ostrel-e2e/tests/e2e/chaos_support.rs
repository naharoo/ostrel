//! What the chaos scenarios share.

use std::time::Duration;

use ostrel_e2e::chaos::{Chaos, REPLAY_VAR, seed_of_case};
use ostrel_e2e::cluster::Cluster;
use ostrel_e2e::wait::{GRACE, bounded, until};
use ostrel_e2e::warehouse::Behaviour;
use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::CallState as WireState;
use ostrel_sdk::{Attachment, Call, CallHandle, Client, Completion, Executed, OutcomeCode};
use tokio::task::JoinSet;

use crate::quotas::CALL_TIMEOUT;
use crate::support::{Test, move_call, recorded};

/// The schedule `draw` makes from the committed seed of `case` in `seeds` (or the seed being replayed), with the
/// source it drew from, which prints the draws.
pub(crate) fn seeded_schedule<S>(
    case: usize,
    seeds: &[u64],
    draw: fn(&mut Chaos) -> S,
) -> Result<(S, Chaos), Box<dyn std::error::Error>> {
    let mut chaos = Chaos::seeded(committed_seed(case, seeds)?);
    Ok((draw(&mut chaos), chaos))
}

/// One nextest case named after the seed it runs, which the compiler checks against the family's list: it runs
/// `run` with the index of the seed.
macro_rules! seed_case {
    ($seeds:expr, $name:ident, $index:expr, $seed:expr, $run:path) => {
        const _: () = assert!($seeds[$index] == $seed, "the case is named after its seed");

        #[tokio::test(flavor = "multi_thread")]
        async fn $name() -> $crate::support::Test {
            $run($index).await
        }
    };
}
pub(crate) use seed_case;

/// The seed case number `case` of a family runs with: its committed seed, or the one the person replaying names.
pub(crate) fn committed_seed(
    case: usize,
    committed: &[u64],
) -> Result<u64, Box<dyn std::error::Error>> {
    let replay = std::env::var(REPLAY_VAR).ok();
    match replay.as_deref() {
        Some(_) => Ok(seed_of_case(case, replay.as_deref())?),
        None => Ok(*committed
            .get(case)
            .ok_or("the case has no committed seed")?),
    }
}

/// Answers once the call is completed in the Backend, as the node reads it.
pub(crate) async fn until_completed(cluster: &Cluster, node: usize, call_id: CallId) -> Test {
    until("the call completed in the Backend", GRACE, || async {
        let status = recorded(cluster, node, call_id).await.ok()?;
        (status.state() == WireState::Completed).then_some(())
    })
    .await?;
    Ok(())
}

/// Kills the node `victim` of the cluster.
pub(crate) async fn kill_node(cluster: &mut Cluster, victim: usize) -> Test {
    cluster
        .nodes
        .get_mut(victim)
        .ok_or("the victim is no node")?
        .kill()
        .await?;
    Ok(())
}

/// A call of the quota-bound op that its responder holds at the gate `held`.
pub(crate) fn held_call(tag: &str) -> Result<Call, Box<dyn std::error::Error>> {
    move_call(&Behaviour::Gate("held".to_owned()), tag, CALL_TIMEOUT)
}

/// What a call that was not admitted ended with: code, what was executed, detail code and `retry_after`.
pub(crate) type Refusal = (OutcomeCode, Executed, String, Option<Duration>);

pub(crate) enum Answer {
    Admitted(CallHandle),
    Refused(Refusal),
    Unexpected(String),
}

/// Sends every call at once, each through the caller at its position modulo the callers, and answers once every
/// one of them has an answer: the position of its caller and admitted (accepted and running) or refused.
pub(crate) async fn storm(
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
