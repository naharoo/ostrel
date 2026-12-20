//! A claim passes over at most `CLAIM_PASS_BOUND` entries of each queue it reads and says when it stopped at that
//! bound, with a continuation: where each queue was left. The Backend keeps nothing of it. The next claim of the
//! same chain carries the continuation and goes on from there; a claim without one starts at the head of every
//! queue.
//!
//! The junk of these tests is invocations the claiming group may not take, queued ahead of the ones it may.

use std::time::Duration;

use ostrel_gateway_proto::identifiers::{AttemptRef, GroupName, OpId};

use super::dedup::concurrently;
use super::group_concurrency::{
    amend, finish, limited_now, place, queued_in, queued_unassigned, refs, responder,
};
use super::samples::{LEASE_TTL, claim_request, group, new_call, op};
use super::scenarios::GROUP;
use super::{BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend};
use crate::types::{
    CallSelector, CancelResult, ClaimContinuation, ClaimRequest, Claimed, NewCall, Registration,
};
use crate::{Backend, BackendError, CLAIM_PASS_BOUND};

/// The most claims a chain of these tests may make before they fail it.
const LONGEST_CHAIN: usize = 12;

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

/// A claim that starts at the head of every queue.
async fn claim_of<B: Backend>(
    backend: &FaultyBackend<B>,
    responder: &Registration,
    claim_id: &str,
    max: u32,
) -> Result<Claimed, ConformanceError> {
    claim_from(backend, responder, claim_id, max, None).await
}

/// A claim that goes on from `continuation`, or starts at the head of every queue without one.
async fn claim_from<B: Backend>(
    backend: &FaultyBackend<B>,
    responder: &Registration,
    claim_id: &str,
    max: u32,
    continuation: Option<&ClaimContinuation>,
) -> Result<Claimed, ConformanceError> {
    Ok(backend
        .claim_invocations(continuation_request(responder, claim_id, max, continuation))
        .await?)
}

fn continuation_request(
    responder: &Registration,
    claim_id: &str,
    max: u32,
    continuation: Option<&ClaimContinuation>,
) -> ClaimRequest {
    ClaimRequest {
        continuation: continuation.cloned(),
        ..claim_request(responder, claim_id, max)
    }
}

/// The claims of one loop of a node: the first starts at the head, each next one goes on from the continuation
/// of the answer before it, until an answer does not stop or has filled `max`.
async fn chain<B: Backend>(
    backend: &FaultyBackend<B>,
    responder: &Registration,
    prefix: String,
    max: u32,
) -> Result<Vec<Claimed>, ConformanceError> {
    let mut answers: Vec<Claimed> = Vec::new();
    let mut continuation = None;
    while answers.len() < LONGEST_CHAIN {
        let claimed = claim_from(
            backend,
            responder,
            &format!("{prefix}-{}", answers.len() + 1),
            max,
            continuation.as_ref(),
        )
        .await?;
        claimed.continuation.clone_into(&mut continuation);
        let filled = u32::try_from(claimed.invocations.len()).is_ok_and(|taken| taken >= max);
        answers.push(claimed);
        if continuation.is_none() || filled {
            break;
        }
    }
    Ok(answers)
}

/// What a claim answered: its attempts and whether it stopped at the bound.
fn answered(claimed: &Claimed) -> (Vec<AttemptRef>, bool) {
    (refs(&claimed.invocations), claimed.continuation.is_some())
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

pub async fn f271_a_claim_stops_at_the_bound_and_the_next_one_goes_on_from_its_continuation<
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
        "one over the bound: the claim takes nothing and says it stopped, with a continuation"
    );
    let second = claim_from(
        backend,
        &responder,
        "claim-2",
        5,
        first.continuation.as_ref(),
    )
    .await?;
    assert_eq!(
        answered(&second),
        (vec![first_attempt(&takeable)], false),
        "the claim that carries the continuation passes the one entry left and takes the invocation"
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

    let answers: Vec<_> = chain(backend, &responder, "claim".to_owned(), 5)
        .await?
        .iter()
        .map(answered)
        .collect();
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

pub async fn f273_every_invocation_that_waited_behind_the_limit_of_its_group_is_claimed_once_oldest_first<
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
        refs(&first.invocations),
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
    for round in 0..QUEUED {
        finish(backend, &running).await?;
        let claimed = claim_of(backend, &responder, &format!("round-{round}"), 1).await?;
        let attempts = refs(&claimed.invocations);
        let [attempt] = attempts.as_slice() else {
            return Err(ConformanceError::Setup {
                what: "a claim with the room of one place takes one invocation",
            });
        };
        running = attempt.clone();
        taken.push(attempt.clone());
    }
    assert_eq!(
        taken,
        queued.iter().map(first_attempt).collect::<Vec<_>>(),
        "each claim that starts at the head takes the oldest one the freed place lets in: all of them, once, in order"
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

pub async fn f275_a_claim_sent_again_returns_the_same_answer_with_its_continuation<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder(backend, "session", GROUP, &[place()]).await?;
    queue_junk(backend, &place(), bound() + 1).await?;
    let takeable = queue_takeable(backend, &place()).await?;

    let sent = continuation_request(&responder, "claim-1", 5, None);
    let first = backend.claim_invocations(sent.clone()).await?;
    let again = backend.claim_invocations(sent).await?;
    assert_eq!(
        (answered(&first), first.continuation.is_some()),
        ((Vec::new(), true), true)
    );
    assert_eq!(
        again, first,
        "the repeat of a claim whose answer was lost is the same answer, continuation included"
    );
    let continued = continuation_request(&responder, "claim-2", 5, first.continuation.as_ref());
    let second = backend.claim_invocations(continued.clone()).await?;
    let second_again = backend.claim_invocations(continued).await?;
    assert_eq!(
        (answered(&second), &second_again),
        ((vec![first_attempt(&takeable)], false), &second),
        "a repeat of a claim that carried a continuation is the same answer, and takes nothing more"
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
        let chains = concurrently(
            responders
                .iter()
                .enumerate()
                .map(|(number, responder)| {
                    chain(backend, responder, format!("round-{round}-{number}"), 1)
                })
                .collect(),
        )
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
        taken.extend(
            chains
                .iter()
                .flatten()
                .flat_map(|claimed| refs(&claimed.invocations)),
        );
    }
    let left: Vec<AttemptRef> = wanted
        .iter()
        .filter(|attempt| !taken.contains(attempt))
        .cloned()
        .collect();
    assert_eq!(
        (sorted(taken), left),
        (sorted(wanted), Vec::new()),
        "{CLAIMERS} chains of claims over {} junk entries claim each of the {TAKEABLE} invocations once within {ROUNDS} rounds",
        3 * bound()
    );
    Ok(())
}

pub async fn f278_a_claim_that_filled_its_max_keeps_nothing_and_the_next_one_starts_at_the_head<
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
    let second = claim_from(
        backend,
        &responder,
        "claim-2",
        3,
        stopped.continuation.as_ref(),
    )
    .await?;
    assert_eq!(
        answered(&second),
        (takeable.iter().take(3).cloned().collect(), false),
        "the claim that carries the continuation passes the 44 left and fills its max with the oldest takeable, in order"
    );
    let third = claim_of(backend, &responder, "claim-3", 3).await?;
    assert_eq!(
        answered(&third),
        (Vec::new(), true),
        "a claim that carries no continuation starts at the head: it passes the first {} again and stops",
        bound()
    );
    let fourth = claim_from(
        backend,
        &responder,
        "claim-4",
        3,
        third.continuation.as_ref(),
    )
    .await?;
    assert_eq!(
        answered(&fourth),
        (takeable.iter().skip(3).cloned().collect(), false),
        "and goes on from its continuation to the rest, in order"
    );
    Ok(())
}

pub async fn f282_an_invocation_behind_passed_over_entries_is_reached_in_one_claim_per_bound<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let mut reached = Vec::new();
    for passed in [0, 255, 256, 257, 600] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let responder = responder(backend, "session", GROUP, &[place()]).await?;
        queue_junk(backend, &place(), passed).await?;
        let takeable = queue_takeable(backend, &place()).await?;

        let claims = chain(backend, &responder, "claim".to_owned(), 2).await?;
        let last = claims.last().map(answered);
        reached.push((passed, claims.len()));
        assert_eq!(
            last,
            Some((vec![first_attempt(&takeable)], false)),
            "behind {passed} passed over the chain ends with the invocation taken"
        );
    }
    assert_eq!(
        reached,
        vec![(0, 1), (255, 1), (256, 1), (257, 2), (600, 3)],
        "claims of a chain, by the entries passed over ahead of the invocation"
    );
    Ok(())
}

pub async fn f283_a_claim_after_a_chain_starts_at_the_head_and_takes_what_a_freed_place_lets_in<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    const BEHIND: usize = 300;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder(backend, "session", GROUP, &[place()]).await?;
    let holder = limited_now(backend, &place(), 1).await?;
    queued_in(backend, &holder, GROUP).await?;
    let running = claim_of(backend, &responder, "claim-0", 1).await?;
    assert_eq!(refs(&running.invocations), vec![first_attempt(&holder)]);
    let head = limited_now(backend, &place(), 1).await?;
    queued_in(backend, &head, GROUP).await?;
    for _ in 0..BEHIND {
        let call = limited_now(backend, &place(), 1).await?;
        queued_in(backend, &call, GROUP).await?;
    }

    let answers: Vec<_> = chain(backend, &responder, "chain".to_owned(), 1)
        .await?
        .iter()
        .map(answered)
        .collect();
    assert_eq!(
        answers,
        vec![(Vec::new(), true), (Vec::new(), false)],
        "no room in the group: the chain passes the {} entries in two claims and takes nothing",
        BEHIND + 1
    );
    finish(backend, &first_attempt(&holder)).await?;
    let fresh = claim_of(backend, &responder, "fresh", 1).await?;
    assert_eq!(
        answered(&fresh),
        (vec![first_attempt(&head)], false),
        "the place is free: one claim that starts at the head takes the oldest entry at once"
    );
    Ok(())
}

pub async fn f284_a_backlog_that_grows_never_lets_a_newer_invocation_pass_an_older_one_that_a_freed_place_admits<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder(backend, "session", GROUP, &[place()]).await?;
    let holder = limited_now(backend, &place(), 1).await?;
    queued_in(backend, &holder, GROUP).await?;
    claim_of(backend, &responder, "claim-0", 1).await?;
    let mut queued = Vec::new();
    for _ in 0..2 {
        let call = limited_now(backend, &place(), 1).await?;
        queued_in(backend, &call, GROUP).await?;
        queued.push(call);
    }
    let idle = claim_of(backend, &responder, "claim-1", 1).await?;
    assert_eq!(
        answered(&idle),
        (Vec::new(), false),
        "no room, nothing to say"
    );

    let mut running = first_attempt(&holder);
    let mut taken = Vec::new();
    for round in 0..4 {
        let call = limited_now(backend, &place(), 1).await?;
        queued_in(backend, &call, GROUP).await?;
        queued.push(call);
        finish(backend, &running).await?;
        let claimed = claim_of(backend, &responder, &format!("round-{round}"), 1).await?;
        let attempts = refs(&claimed.invocations);
        let [attempt] = attempts.as_slice() else {
            return Err(ConformanceError::Setup {
                what: "a claim with the room of one place takes one invocation",
            });
        };
        running = attempt.clone();
        taken.push(attempt.clone());
    }
    assert_eq!(
        taken,
        queued.iter().take(4).map(first_attempt).collect::<Vec<_>>(),
        "each freed place admits the oldest invocation that waits, however many arrived since"
    );
    Ok(())
}

pub async fn f285_a_claim_id_sent_again_with_another_continuation_or_none_is_a_reused_id<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder(backend, "session", GROUP, &[place()]).await?;
    queue_junk(backend, &place(), 2 * bound() + 1).await?;
    queue_takeable(backend, &place()).await?;
    let stopped = claim_of(backend, &responder, "claim-1", 5).await?;
    assert!(
        stopped.continuation.is_some(),
        "the first claim stops with a continuation"
    );
    let second = claim_from(
        backend,
        &responder,
        "claim-2",
        5,
        stopped.continuation.as_ref(),
    )
    .await?;
    assert_ne!(
        second.continuation, stopped.continuation,
        "the second claim stops again, further on"
    );

    let without = claim_of(backend, &responder, "claim-2", 5).await;
    let with = claim_from(
        backend,
        &responder,
        "claim-1",
        5,
        stopped.continuation.as_ref(),
    )
    .await;
    assert!(
        matches!(
            without,
            Err(ConformanceError::Backend(BackendError::Conflict { .. }))
        ),
        "a claim made with a continuation, sent again without: {without:?}"
    );
    let other = claim_from(
        backend,
        &responder,
        "claim-2",
        5,
        second.continuation.as_ref(),
    )
    .await;
    assert!(
        matches!(
            other,
            Err(ConformanceError::Backend(BackendError::Conflict { .. }))
        ),
        "a claim made from one continuation, sent again from another: {other:?}"
    );
    assert!(
        matches!(
            with,
            Err(ConformanceError::Backend(BackendError::Conflict { .. }))
        ),
        "a claim made without one, sent again with one: {with:?}"
    );
    Ok(())
}

pub async fn f286_a_continuation_of_another_registration_or_a_garbled_one_is_invalid_and_writes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder(backend, "session", GROUP, &[place()]).await?;
    let other = super::group_concurrency::responder(backend, "other", GROUP, &[place()]).await?;
    queue_junk(backend, &place(), bound() + 1).await?;
    let takeable = queue_takeable(backend, &place()).await?;
    let stopped = claim_of(backend, &responder, "claim-1", 5).await?;
    let garbled =
        ClaimContinuation::try_from("garbled").map_err(|_empty| ConformanceError::Setup {
            what: "a sample continuation is not empty",
        })?;

    let foreign = claim_from(backend, &other, "claim-2", 5, stopped.continuation.as_ref()).await;
    let unreadable = claim_from(backend, &other, "claim-3", 5, Some(&garbled)).await;
    for (name, refused) in [
        ("another registration's", foreign),
        ("a garbled", unreadable),
    ] {
        assert!(
            matches!(
                refused,
                Err(ConformanceError::Backend(BackendError::Invalid { .. }))
            ),
            "{name} continuation is invalid: {refused:?}"
        );
    }
    let fresh = claim_of(backend, &other, "claim-2", 5).await?;
    assert_eq!(
        answered(&fresh),
        (Vec::new(), true),
        "nothing was written: the refused claim id is free and the next claim starts at the head"
    );
    let continued = claim_from(backend, &other, "claim-3", 5, fresh.continuation.as_ref()).await?;
    assert_eq!(
        answered(&continued),
        (vec![first_attempt(&takeable)], false),
        "and a continuation of its own registration is accepted"
    );
    Ok(())
}

pub async fn f287_a_continuation_whose_entry_left_the_queue_goes_on_after_its_place_and_not_from_the_head<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder(backend, "session", GROUP, &[place()]).await?;
    let holder = limited_now(backend, &place(), 1).await?;
    queued_in(backend, &holder, GROUP).await?;
    let running = claim_of(backend, &responder, "claim-0", 1).await?;
    assert_eq!(refs(&running.invocations), vec![first_attempt(&holder)]);
    let mut waiting = Vec::new();
    for _ in 0..bound() + 2 {
        let call = limited_now(backend, &place(), 1).await?;
        queued_in(backend, &call, GROUP).await?;
        waiting.push(call);
    }
    let stopped = claim_of(backend, &responder, "claim-1", 1).await?;
    assert_eq!(
        answered(&stopped),
        (Vec::new(), true),
        "the group is full: the claim passes over the bound and stops"
    );
    finish(backend, &first_attempt(&holder)).await?;
    let nth = |index: usize| {
        waiting.get(index).ok_or(ConformanceError::Setup {
            what: "the call waiting at this place was queued",
        })
    };
    let (oldest, at_the_point, after_the_point) = (nth(0)?, nth(bound() - 1)?, nth(bound())?);
    let cancelled = backend
        .cancel(
            CallSelector::CallId(at_the_point.call_id),
            super::dedup::cancel_request(),
        )
        .await?;
    assert!(
        matches!(cancelled, CancelResult::Finished { .. }),
        "the entry the continuation names leaves the queue: {cancelled:?}"
    );

    let continued = claim_from(
        backend,
        &responder,
        "claim-2",
        1,
        stopped.continuation.as_ref(),
    )
    .await?;
    assert_eq!(
        answered(&continued),
        (vec![first_attempt(after_the_point)], false),
        "the continuation is placed by the order of the entry that left: the claim takes the entry after it, not the older ones ahead that the freed place now admits"
    );
    finish(backend, &first_attempt(after_the_point)).await?;
    let fresh = claim_of(backend, &responder, "claim-3", 1).await?;
    assert_eq!(
        answered(&fresh),
        (vec![first_attempt(oldest)], false),
        "and the older entries were takeable all along: a claim that starts at the head takes the oldest"
    );
    Ok(())
}

/// Refuses `claim` as `Invalid`, saying `what` it was.
fn assert_invalid(claim: &Result<Claimed, ConformanceError>, what: &str) {
    assert!(
        matches!(
            claim,
            Err(ConformanceError::Backend(BackendError::Invalid { .. }))
        ),
        "{what} is invalid: {claim:?}"
    );
}

pub async fn f310_a_continuation_that_names_an_op_the_registration_no_longer_serves_is_invalid_and_writes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder(backend, "session", GROUP, &[place(), amend()]).await?;
    queue_junk(backend, &place(), bound() + 1).await?;
    queue_junk(backend, &amend(), bound() + 1).await?;
    let stopped = claim_of(backend, &responder, "claim-1", 5).await?;
    assert_eq!(
        answered(&stopped),
        (Vec::new(), true),
        "the claim stops at the bound of the queues of both ops"
    );
    fixture.clock().advance(LEASE_TTL)?;
    let narrowed = Registration {
        ops: vec![place()],
        ..responder
    };
    backend.register(narrowed.clone()).await?;

    let refused = claim_from(
        backend,
        &narrowed,
        "claim-2",
        5,
        stopped.continuation.as_ref(),
    )
    .await;

    assert_invalid(
        &refused,
        "a continuation that names an op the registration does not serve",
    );
    let fresh = claim_of(backend, &narrowed, "claim-2", 5).await?;
    assert_eq!(
        answered(&fresh),
        (Vec::new(), true),
        "nothing was written: the refused claim id is free and the next claim starts at the head"
    );
    Ok(())
}

pub async fn f311_a_continuation_that_names_a_queue_of_another_group_than_the_registrations_is_invalid_and_writes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder(backend, "session", GROUP, &[place()]).await?;
    let holder = limited_now(backend, &place(), 1).await?;
    queued_in(backend, &holder, GROUP).await?;
    let running = claim_of(backend, &responder, "claim-0", 1).await?;
    assert_eq!(refs(&running.invocations), vec![first_attempt(&holder)]);
    for _ in 0..=bound() {
        let call = limited_now(backend, &place(), 1).await?;
        queued_in(backend, &call, GROUP).await?;
    }
    let stopped = claim_of(backend, &responder, "claim-1", 1).await?;
    assert_eq!(
        answered(&stopped),
        (Vec::new(), true),
        "the group is full: the claim passes over the bound of its queue and stops"
    );
    fixture.clock().advance(LEASE_TTL)?;
    let moved = Registration {
        group: group("canary"),
        ..responder
    };
    backend.register(moved.clone()).await?;

    let refused = claim_from(backend, &moved, "claim-2", 1, stopped.continuation.as_ref()).await;

    assert_invalid(
        &refused,
        "a continuation that names the queue of another group",
    );
    let fresh = claim_of(backend, &moved, "claim-2", 1).await?;
    assert_eq!(
        answered(&fresh),
        (Vec::new(), false),
        "nothing was written: the refused claim id is free and the claim of the new group reads its own empty queues"
    );
    Ok(())
}

pub async fn f312_a_continuation_of_the_registration_with_something_after_its_position_is_invalid_and_writes_nothing<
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
    let Some(handed_out) = stopped.continuation.as_ref() else {
        return Err(ConformanceError::Setup {
            what: "the claim stopped at the bound and handed out a continuation",
        });
    };
    let extended = ClaimContinuation::try_from(format!("{handed_out}!")).map_err(|_empty| {
        ConformanceError::Setup {
            what: "a continuation with something added is not empty",
        }
    })?;

    let refused = claim_from(backend, &responder, "claim-2", 5, Some(&extended)).await;

    assert_invalid(
        &refused,
        "a continuation of the registration with something after its position",
    );
    let continued = claim_from(
        backend,
        &responder,
        "claim-2",
        5,
        stopped.continuation.as_ref(),
    )
    .await?;
    assert_eq!(
        answered(&continued),
        (vec![first_attempt(&takeable)], false),
        "nothing was written: the refused claim id is free and the continuation as handed out is accepted"
    );
    Ok(())
}

/// The step the clock takes before the waiting call at an index is queued, `Duration::ZERO` for a call that is
/// queued in the same instant as the one before it.
type Spacing = fn(usize) -> Duration;

const TICK: Duration = Duration::from_millis(1);

/// A group that is full, `bound() + 2` calls waiting for it, one claim that stops at the bound with the entry
/// at the bound as its place, and that entry cancelled: the next claim must take the entry after it and not
/// an older one that the freed place now admits. `spacing` fixes which of the entries share an enqueue time.
async fn a_continuation_whose_entry_left_goes_on_after_it<F: BackendFactory>(
    factory: &F,
    spacing: Spacing,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder(backend, "session", GROUP, &[place()]).await?;
    let holder = limited_now(backend, &place(), 1).await?;
    queued_in(backend, &holder, GROUP).await?;
    let running = claim_of(backend, &responder, "claim-0", 1).await?;
    assert_eq!(refs(&running.invocations), vec![first_attempt(&holder)]);
    let mut waiting = Vec::new();
    for index in 0..bound() + 2 {
        fixture.clock().advance(spacing(index))?;
        let call = limited_now(backend, &place(), 1).await?;
        queued_in(backend, &call, GROUP).await?;
        waiting.push(call);
    }
    let stopped = claim_of(backend, &responder, "claim-1", 1).await?;
    assert_eq!(
        answered(&stopped),
        (Vec::new(), true),
        "the group is full: the claim passes over the bound and stops"
    );
    finish(backend, &first_attempt(&holder)).await?;
    let nth = |index: usize| {
        waiting.get(index).ok_or(ConformanceError::Setup {
            what: "the call waiting at this place was queued",
        })
    };
    let (oldest, at_the_point, after_the_point) = (nth(0)?, nth(bound() - 1)?, nth(bound())?);
    let cancelled = backend
        .cancel(
            CallSelector::CallId(at_the_point.call_id),
            super::dedup::cancel_request(),
        )
        .await?;
    assert!(
        matches!(cancelled, CancelResult::Finished { .. }),
        "the entry the continuation names leaves the queue: {cancelled:?}"
    );

    let continued = claim_from(
        backend,
        &responder,
        "claim-2",
        1,
        stopped.continuation.as_ref(),
    )
    .await?;
    assert_eq!(
        answered(&continued),
        (vec![first_attempt(after_the_point)], false),
        "the claim takes the entry after the one that left, not an older one ahead of it"
    );
    finish(backend, &first_attempt(after_the_point)).await?;
    let fresh = claim_of(backend, &responder, "claim-3", 1).await?;
    assert_eq!(
        answered(&fresh),
        (vec![first_attempt(oldest)], false),
        "and the older entries were takeable all along: a claim that starts at the head takes the oldest"
    );
    Ok(())
}

pub async fn f313_a_continuation_whose_entry_left_a_queue_of_entries_queued_at_distinct_times_goes_on_after_its_time<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_continuation_whose_entry_left_goes_on_after_it(factory, |_index| TICK).await
}

pub async fn f314_a_continuation_whose_entry_left_a_queue_of_entries_queued_at_one_time_goes_on_after_it_among_them<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_continuation_whose_entry_left_goes_on_after_it(factory, |index| {
        if index == bound() {
            Duration::ZERO
        } else {
            TICK
        }
    })
    .await
}

pub async fn f315_a_queue_a_claim_read_to_its_end_is_not_read_again_by_the_claims_that_go_on_from_it<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let responder = responder(backend, "session", GROUP, &[place(), amend()]).await?;
    queue_junk(backend, &place(), bound() + 1).await?;
    let in_place = queue_takeable(backend, &place()).await?;
    let first_in_amend = queue_takeable(backend, &amend()).await?;
    let first = claim_of(backend, &responder, "claim-1", 5).await?;
    assert_eq!(
        answered(&first),
        (vec![first_attempt(&first_in_amend)], true),
        "the claim reads the queue of the one op to its end and stops at the bound of the other"
    );
    let later_in_amend = queue_takeable(backend, &amend()).await?;

    let continued = claim_from(
        backend,
        &responder,
        "claim-2",
        5,
        first.continuation.as_ref(),
    )
    .await?;

    assert_eq!(
        answered(&continued),
        (vec![first_attempt(&in_place)], false),
        "the claim that goes on takes what is left behind the bound and leaves the queue read to its end alone"
    );
    let fresh = claim_of(backend, &responder, "claim-3", 5).await?;
    assert_eq!(
        answered(&fresh),
        (vec![first_attempt(&later_in_amend)], true),
        "a claim that starts at the head reads that queue again and takes the entry queued since, and stops again at the bound of the other"
    );
    Ok(())
}
