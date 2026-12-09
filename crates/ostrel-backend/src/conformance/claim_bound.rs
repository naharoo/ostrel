//! A claim passes over at most `CLAIM_PASS_BOUND` entries of each queue it reads, says when it stopped at that
//! bound, and keeps a cursor per registration and queue so that its next claim goes on from there. A claim that
//! reaches the end of a queue ends the sweep: the next one starts at the head again.
//!
//! The junk of these tests is invocations the claiming group may not take, queued ahead of the ones it may.

use ostrel_proto::identifiers::{AttemptRef, GroupName, OpId};

use super::dedup::concurrently;
use super::group_concurrency::{
    finish, limited_now, place, queued_in, queued_unassigned, refs, responder,
};
use super::samples::{claim_request, group, new_call, op};
use super::scenarios::GROUP;
use super::{BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend};
use crate::types::{Claimed, NewCall, Registration};
use crate::{Backend, CLAIM_PASS_BOUND};

fn bound() -> usize {
    usize::try_from(CLAIM_PASS_BOUND).unwrap_or(usize::MAX)
}

fn elsewhere() -> Vec<GroupName> {
    vec![group("elsewhere")]
}

/// Queues `count` invocations of `op` in its unassigned queue that only the group `elsewhere` may claim.
async fn queue_junk<B: Backend>(
    backend: &FaultyBackend<B>,
    op: &OpId,
    count: usize,
) -> Result<(), ConformanceError> {
    for _ in 0..count {
        let call = new_call(op, backend.now().await?);
        queued_unassigned(backend, &call, Some(elsewhere())).await?;
    }
    Ok(())
}

/// Queues one invocation of `op` in the unassigned queue that any group may claim.
async fn queue_takeable<B: Backend>(
    backend: &FaultyBackend<B>,
    op: &OpId,
) -> Result<NewCall, ConformanceError> {
    let call = new_call(op, backend.now().await?);
    queued_unassigned(backend, &call, None).await?;
    Ok(call)
}

async fn claim_of<B: Backend>(
    backend: &FaultyBackend<B>,
    responder: &Registration,
    claim_id: &str,
    max: u32,
) -> Result<Claimed, ConformanceError> {
    Ok(backend
        .claim_invocations(claim_request(responder, claim_id, max))
        .await?)
}

/// What a claim answered: its attempts and whether it stopped at the bound.
fn answered(claimed: &Claimed) -> (Vec<AttemptRef>, bool) {
    (refs(claimed), claimed.stopped_at_bound)
}

fn sorted(mut attempts: Vec<AttemptRef>) -> Vec<AttemptRef> {
    attempts.sort_by_key(|attempt| format!("{attempt:?}"));
    attempts
}

fn first_attempt(call: &NewCall) -> AttemptRef {
    super::samples::unicast_attempt(call.call_id, 1)
}

pub async fn f270_a_claim_that_passes_over_the_bound_or_fewer_ahead_of_an_invocation_takes_it_and_does_not_stop<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for (passed, name) in [(bound() - 1, "one under"), (bound(), "exactly at")] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let responder = responder(backend, "session", GROUP, &[place()]).await?;
        queue_junk(backend, &place(), passed).await?;
        let takeable = queue_takeable(backend, &place()).await?;

        let claimed = claim_of(backend, &responder, "claim-1", 5).await?;
        assert_eq!(
            answered(&claimed),
            (vec![first_attempt(&takeable)], false),
            "{name} the bound passed over ahead of the invocation: one claim takes it and has not stopped"
        );
    }
    Ok(())
}

pub async fn f271_a_claim_stops_at_the_bound_and_the_next_one_goes_on_from_there<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder(backend, "session", GROUP, &[place()]).await?;
    queue_junk(backend, &place(), bound() + 1).await?;
    let takeable = queue_takeable(backend, &place()).await?;

    let first = claim_of(backend, &responder, "claim-1", 5).await?;
    assert_eq!(
        answered(&first),
        (Vec::new(), true),
        "one over the bound: the claim takes nothing and says it stopped"
    );
    let second = claim_of(backend, &responder, "claim-2", 5).await?;
    assert_eq!(
        answered(&second),
        (vec![first_attempt(&takeable)], false),
        "the next claim goes on from the cursor, passes the one entry left and takes the invocation"
    );
    Ok(())
}

pub async fn f272_a_claim_behind_many_times_the_bound_reaches_the_invocation_after_one_claim_per_bound<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder(backend, "session", GROUP, &[place()]).await?;
    queue_junk(backend, &place(), 600).await?;
    let takeable = queue_takeable(backend, &place()).await?;

    let mut answers = Vec::new();
    for number in 1..=3 {
        let claimed = claim_of(backend, &responder, &format!("claim-{number}"), 5).await?;
        answers.push(answered(&claimed));
    }
    assert_eq!(
        answers,
        vec![
            (Vec::new(), true),
            (Vec::new(), true),
            (vec![first_attempt(&takeable)], false)
        ],
        "600 passed over: two claims stop at the bound, the third passes the 88 left and takes the invocation"
    );
    Ok(())
}

pub async fn f273_an_invocation_behind_the_cursor_that_becomes_takeable_is_reached_by_a_later_sweep<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    const QUEUED: usize = 300;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder(backend, "session", GROUP, &[place()]).await?;
    let holder = limited_now(backend, &place(), 1).await?;
    queued_in(backend, &holder, GROUP).await?;
    let first = claim_of(backend, &responder, "claim-0", 1).await?;
    assert_eq!(
        refs(&first),
        vec![first_attempt(&holder)],
        "the group's one place of the op is taken"
    );
    let mut queued = Vec::new();
    for _ in 0..QUEUED {
        let call = limited_now(backend, &place(), 1).await?;
        queued_in(backend, &call, GROUP).await?;
        queued.push(call);
    }

    let stopped = claim_of(backend, &responder, "claim-1", 1).await?;
    assert_eq!(
        answered(&stopped),
        (Vec::new(), true),
        "no room in the group: the claim passes over the bound and stops"
    );

    let mut running = first_attempt(&holder);
    let mut taken = Vec::new();
    for round in 0..QUEUED * 3 {
        if taken.len() == QUEUED {
            break;
        }
        finish(backend, &running).await?;
        let claimed = claim_of(backend, &responder, &format!("round-{round}"), 1).await?;
        if let [attempt] = refs(&claimed).as_slice() {
            running = attempt.clone();
            taken.push(attempt.clone());
        }
    }
    assert_eq!(
        sorted(taken),
        sorted(queued.iter().map(first_attempt).collect()),
        "every invocation that waited behind the group's limit is claimed once, the ones behind the cursor too"
    );
    Ok(())
}

pub async fn f274_the_bound_of_one_op_leaves_another_op_of_the_registration_its_turn<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let other_op = op("acme.orders.v1.Orders/Amend");
    let responder = responder(backend, "session", GROUP, &[place(), other_op.clone()]).await?;
    queue_junk(backend, &place(), 2 * bound()).await?;
    queue_junk(backend, &other_op, 2).await?;
    let takeable = queue_takeable(backend, &other_op).await?;

    let claimed = claim_of(backend, &responder, "claim-1", 5).await?;
    assert_eq!(
        answered(&claimed),
        (vec![first_attempt(&takeable)], true),
        "the busy op stops at the bound, and the other op's invocation behind two passed over is still taken"
    );
    Ok(())
}

pub async fn f275_a_claim_sent_again_returns_the_same_answer_and_moves_the_cursor_once<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder(backend, "session", GROUP, &[place()]).await?;
    queue_junk(backend, &place(), bound() + 1).await?;
    let takeable = queue_takeable(backend, &place()).await?;

    let sent = claim_request(&responder, "claim-1", 5);
    let first = backend.claim_invocations(sent.clone()).await?;
    let again = backend.claim_invocations(sent).await?;
    assert_eq!(
        (answered(&first), answered(&again)),
        ((Vec::new(), true), (Vec::new(), true)),
        "the repeat of a claim whose answer was lost is the same answer: it did not go on from the cursor"
    );
    let next = claim_of(backend, &responder, "claim-2", 5).await?;
    assert_eq!(
        answered(&next),
        (vec![first_attempt(&takeable)], false),
        "and the cursor moved once, so the next claim finds the invocation after one entry"
    );
    Ok(())
}

pub async fn f276_fifty_parallel_claimers_behind_more_than_the_bound_claim_every_invocation_once<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    const CLAIMERS: usize = 50;
    const TAKEABLE: usize = 40;
    const ROUNDS: usize = 40;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    queue_junk(backend, &place(), 3 * bound()).await?;
    let mut wanted = Vec::new();
    for _ in 0..TAKEABLE {
        wanted.push(first_attempt(&queue_takeable(backend, &place()).await?));
    }
    let mut responders = Vec::new();
    for number in 0..CLAIMERS {
        responders.push(responder(backend, &format!("session-{number}"), GROUP, &[place()]).await?);
    }

    let mut taken: Vec<AttemptRef> = Vec::new();
    for round in 0..ROUNDS {
        if taken.len() == TAKEABLE {
            break;
        }
        let answers = concurrently(
            responders
                .iter()
                .enumerate()
                .map(|(number, responder)| {
                    backend.claim_invocations(claim_request(
                        responder,
                        &format!("round-{round}-{number}"),
                        1,
                    ))
                })
                .collect(),
        )
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
        taken.extend(answers.iter().flat_map(|claimed| refs(claimed)));
    }
    let left: Vec<AttemptRef> = wanted
        .iter()
        .filter(|attempt| !taken.contains(attempt))
        .cloned()
        .collect();
    assert_eq!(
        (sorted(taken), left),
        (sorted(wanted), Vec::new()),
        "{CLAIMERS} claimers over {} junk entries claim each of the {TAKEABLE} invocations once within {ROUNDS} rounds",
        3 * bound()
    );
    Ok(())
}

pub async fn f277_a_registration_that_deregisters_loses_its_cursor_and_only_rescans<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder(backend, "session", GROUP, &[place()]).await?;
    queue_junk(backend, &place(), bound() + 1).await?;
    let takeable = queue_takeable(backend, &place()).await?;
    let stopped = claim_of(backend, &responder, "claim-1", 5).await?;
    assert_eq!(answered(&stopped), (Vec::new(), true), "the cursor is set");

    backend.deregister(&responder.reg_id).await?;
    backend.register(responder.clone()).await?;
    let rescan = claim_of(backend, &responder, "claim-2", 5).await?;
    assert_eq!(
        answered(&rescan),
        (Vec::new(), true),
        "the lost cursor costs a rescan from the head: the claim passes the bound again"
    );
    let found = claim_of(backend, &responder, "claim-3", 5).await?;
    assert_eq!(
        answered(&found),
        (vec![first_attempt(&takeable)], false),
        "and nothing is lost: the sweep goes on and takes the invocation"
    );
    Ok(())
}

pub async fn f278_a_claim_that_began_at_a_cursor_and_filled_its_max_leaves_the_sweep_where_it_ended<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder(backend, "session", GROUP, &[place()]).await?;
    queue_junk(backend, &place(), bound() + 44).await?;
    let mut takeable = Vec::new();
    for _ in 0..6 {
        takeable.push(first_attempt(&queue_takeable(backend, &place()).await?));
    }

    let stopped = claim_of(backend, &responder, "claim-1", 3).await?;
    assert_eq!(
        answered(&stopped),
        (Vec::new(), true),
        "the first claim stops"
    );
    let second = claim_of(backend, &responder, "claim-2", 3).await?;
    assert_eq!(
        answered(&second),
        (takeable.iter().take(3).cloned().collect(), false),
        "the second passes the 44 left and fills its max with the oldest takeable, in order"
    );
    let third = claim_of(backend, &responder, "claim-3", 3).await?;
    assert_eq!(
        answered(&third),
        (takeable.iter().skip(3).cloned().collect(), false),
        "the third goes on where the second ended: it does not pass the first {} again",
        bound()
    );
    Ok(())
}
