//! The attempts of a call without a group limit run in the same per-(op, group) set as the limited ones: a
//! limited call of the op counts them, lapsed ones count for nothing, and an end frees exactly one place.

use std::time::Duration;

use ostrel_gateway_proto::identifiers::AttemptRef;
use ostrel_values::NodeId;

use super::dedup::concurrently;
use super::dispatch_and_claim::{
    admitted, claimed, combined, only_dispatched, responder, state_of,
};
use super::group_concurrency::{claim, distinct, limited_now, place, queued_in, refs};
use super::retrying::{SHORT_LEASE, lost};
use super::samples::{
    claim_request, group, later, new_call, nobody, registration, session, unicast_attempt,
};
use super::scenarios::{GROUP, app_error, ok_result};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::Backend;
use crate::types::{CallState, Next, NotClaimed, Registration, Transition};

const SECOND: Duration = Duration::from_secs(1);

/// Queues `count` calls of `place()` that carry no group limit and has a new responder claim them for `lease`.
async fn unlimited_running<B: Backend>(
    backend: &FaultyBackend<B>,
    count: u32,
    lease: Duration,
) -> Result<Vec<AttemptRef>, ConformanceError> {
    for _ in 0..count {
        let call = new_call(&place(), backend.now().await?);
        queued_in(backend, &call, GROUP).await?;
    }
    let bulk = registration(
        &session("unlimited-session"),
        NodeId::generate(),
        &group(GROUP),
        &[place()],
    );
    backend.register(bulk.clone()).await?;
    let mut request = claim_request(&bulk, &format!("unlimited-for-{}", lease.as_secs()), count);
    request.lease_ttl = lease;
    let taken = refs(&backend.claim_invocations(request).await?.invocations);
    assert_eq!(
        taken.len(),
        usize::try_from(count).unwrap_or(usize::MAX),
        "the unlimited calls are all claimed: nothing limits them"
    );
    Ok(taken)
}

async fn queue_limited<B: Backend>(
    backend: &FaultyBackend<B>,
    count: u32,
    limit: u32,
) -> Result<(), ConformanceError> {
    for _ in 0..count {
        let call = limited_now(backend, &place(), limit).await?;
        queued_in(backend, &call, GROUP).await?;
    }
    Ok(())
}

async fn prober<B: Backend>(backend: &FaultyBackend<B>) -> Result<Registration, ConformanceError> {
    super::group_concurrency::responder(backend, "prober-session", GROUP, &[place()]).await
}

async fn running_in_group<B: Backend>(backend: &FaultyBackend<B>) -> Result<u64, ConformanceError> {
    Ok(backend
        .members(&place(), &nobody())
        .await?
        .into_iter()
        .filter(|info| info.group == group(GROUP))
        .map(|info| info.running_attempts)
        .sum())
}

fn first_of(attempts: &[AttemptRef], number: usize) -> Result<AttemptRef, ConformanceError> {
    attempts
        .get(number)
        .cloned()
        .ok_or(ConformanceError::Setup {
            what: "the unlimited attempt is running",
        })
}

pub async fn f473_a_limited_call_counts_the_unlimited_attempts_of_its_op_and_never_passes_its_limit<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let unlimited = unlimited_running(backend, 3, Duration::from_secs(30)).await?;
    queue_limited(backend, 6, 5).await?;
    let prober = prober(backend).await?;

    let first = claim(backend, &prober, "claim-1", 4).await?;
    assert_eq!(
        first.len(),
        2,
        "three unlimited attempts run, so a limit of five leaves two places"
    );
    assert_eq!(
        claim(backend, &prober, "claim-2", 4).await?,
        Vec::new(),
        "a third is refused while five run"
    );
    assert_eq!(running_in_group(backend).await?, 5, "five attempts run");

    backend
        .complete(&first_of(&unlimited, 0)?, ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        claim(backend, &prober, "claim-3", 4).await?.len(),
        1,
        "an unlimited attempt that ended frees one place for a limited call"
    );
    let limited_taken = first_of(&refs(&first), 0)?;
    super::group_concurrency::finish(backend, &limited_taken).await?;
    assert_eq!(
        claim(backend, &prober, "claim-4", 4).await?.len(),
        1,
        "a limited attempt that ended frees one place"
    );
    assert_eq!(
        claim(backend, &prober, "claim-5", 4).await?,
        Vec::new(),
        "and the group is full again"
    );
    Ok(())
}

pub async fn f474_a_limited_call_dispatched_and_claimed_counts_the_unlimited_attempts_of_its_op<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let r = responder(backend, "s1", GROUP, &[place()], 20).await?;
    let mut unlimited = Vec::new();
    for number in 0..3 {
        let call = admitted(backend, &place()).await?;
        let invocation =
            claimed(combined(backend, &call, &r, &format!("unlimited-{number}")).await?)?;
        unlimited.push(invocation.attempt_ref);
    }
    for number in 0..2 {
        let call = limited_now(backend, &place(), 5).await?;
        backend.admit(call.clone()).await?;
        claimed(combined(backend, &call, &r, &format!("limited-{number}")).await?)?;
    }

    let refused = limited_now(backend, &place(), 5).await?;
    backend.admit(refused.clone()).await?;
    let (transition, because) =
        only_dispatched(combined(backend, &refused, &r, "limited-refused").await?)?;
    assert!(
        matches!(transition, Transition::Applied(_)),
        "{transition:?}"
    );
    assert_eq!(
        because,
        NotClaimed::GroupAtLimit,
        "three unlimited and two limited attempts run: the group is at the limit of five"
    );
    assert_eq!(
        state_of(backend, &refused.call_id).await?,
        CallState::Queued
    );
    let refused_attempt = unicast_attempt(refused.call_id, 1);

    backend
        .complete(&first_of(&unlimited, 1)?, ok_result("done"), Next::Final)
        .await?;
    let taken = claim(backend, &r, "after-an-end", 2).await?;
    assert_eq!(
        refs(&taken),
        vec![refused_attempt],
        "an unlimited attempt that ended frees one place, which the queued call takes"
    );
    Ok(())
}

pub async fn f475_parallel_claims_for_a_limited_call_among_unlimited_attempts_take_exactly_the_free_places<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    const CLAIMERS: usize = 20;
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    unlimited_running(backend, 3, Duration::from_secs(30)).await?;
    queue_limited(backend, 10, 5).await?;
    let mut responders = Vec::new();
    for number in 0..CLAIMERS {
        responders.push(
            super::group_concurrency::responder(
                backend,
                &format!("session-{number}"),
                GROUP,
                &[place()],
            )
            .await?,
        );
    }

    let claims = concurrently(
        responders
            .iter()
            .enumerate()
            .map(|(number, responder)| {
                backend.claim_invocations(claim_request(responder, &format!("race-{number}"), 1))
            })
            .collect(),
    )
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;
    let taken: Vec<AttemptRef> = claims
        .iter()
        .flat_map(|claimed| refs(&claimed.invocations))
        .collect();
    assert_eq!(
        (taken.len(), distinct(&taken)),
        (2, 2),
        "{CLAIMERS} parallel claimers take exactly the two places three unlimited attempts leave of five"
    );
    assert_eq!(running_in_group(backend).await?, 5, "five attempts run");
    Ok(())
}

pub async fn f476_an_unlimited_attempt_whose_lease_has_passed_counts_for_no_limited_call_and_no_member_count<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    unlimited_running(backend, 3, SHORT_LEASE).await?;
    queue_limited(backend, 6, 3).await?;
    let prober = prober(backend).await?;
    assert_eq!(
        running_in_group(backend).await?,
        3,
        "while their leases hold"
    );
    assert_eq!(
        claim(backend, &prober, "while-leased", 3).await?,
        Vec::new(),
        "three unlimited attempts within their leases fill a limit of three"
    );

    fixture
        .clock()
        .set(later(conformance_start(), SHORT_LEASE + SECOND))?;
    assert_eq!(
        running_in_group(backend).await?,
        0,
        "attempts whose lease has passed run no more, though no reaper has ended them"
    );
    let taken = claim(backend, &prober, "after-the-lease", 3).await?;
    assert_eq!(
        taken.len(),
        3,
        "a limited call finds the whole limit free once the unlimited leases have lapsed"
    );

    let fresh = new_call(&place(), backend.now().await?);
    queued_in(backend, &fresh, GROUP).await?;
    let unlimited_taker =
        super::group_concurrency::responder(backend, "late-unlimited", GROUP, &[place()]).await?;
    assert_eq!(
        claim(backend, &unlimited_taker, "unlimited-after-the-lease", 1)
            .await?
            .len(),
        1,
        "an unlimited call is claimed whatever runs"
    );
    assert_eq!(
        running_in_group(backend).await?,
        4,
        "the lapsed attempts count for nothing: three limited and one unlimited run"
    );
    Ok(())
}

pub async fn f477_an_unlimited_attempt_that_ends_frees_exactly_one_place_for_a_limited_call<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut unlimited = unlimited_running(backend, 2, Duration::from_secs(30)).await?;
    unlimited.extend(unlimited_running(backend, 1, SHORT_LEASE).await?);
    queue_limited(backend, 6, 3).await?;
    let prober = prober(backend).await?;
    assert_eq!(
        claim(backend, &prober, "claim-0", 3).await?,
        Vec::new(),
        "three unlimited attempts fill a limit of three"
    );

    backend
        .complete(&first_of(&unlimited, 0)?, ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        claim(backend, &prober, "after-a-result", 3).await?.len(),
        1,
        "a result frees exactly one place"
    );
    backend
        .complete(&first_of(&unlimited, 1)?, app_error(false), Next::Final)
        .await?;
    assert_eq!(
        claim(backend, &prober, "after-an-error", 3).await?.len(),
        1,
        "a final error frees exactly one place"
    );
    fixture
        .clock()
        .set(later(conformance_start(), SHORT_LEASE))?;
    let ended = backend
        .resolve(lost(&first_of(&unlimited, 2)?, Next::Final))
        .await?;
    assert!(matches!(ended, Transition::Applied(_)), "{ended:?}");
    assert_eq!(
        claim(backend, &prober, "after-a-lost-lease", 3)
            .await?
            .len(),
        1,
        "the attempt resolved as lost had run out its lease already: its place was free before the resolve, and stays free"
    );
    assert_eq!(
        claim(backend, &prober, "after-them-all", 3).await?,
        Vec::new(),
        "and the group is full of limited attempts"
    );
    assert_eq!(running_in_group(backend).await?, 3);
    Ok(())
}

/// Queues one call of `place()` at the second `at` after the start, so that the queue holds them in the order the
/// scenario names: `limit` is the call's group limit, none for an unlimited call.
async fn queued_at<B: Backend>(
    fixture: &ConformanceFixture<B>,
    at: u32,
    limit: Option<u32>,
) -> Result<crate::types::NewCall, ConformanceError> {
    fixture
        .clock()
        .set(later(conformance_start(), SECOND * at))?;
    let backend = fixture.backend();
    let call = match limit {
        Some(limit) => limited_now(backend, &place(), limit).await?,
        None => new_call(&place(), backend.now().await?),
    };
    queued_in(backend, &call, GROUP).await?;
    Ok(call)
}

fn same_attempts(taken: &[AttemptRef], expected: &[AttemptRef]) -> bool {
    taken.len() == expected.len() && expected.iter().all(|attempt| taken.contains(attempt))
}

pub async fn f478_one_claim_that_takes_an_unlimited_call_then_limited_ones_counts_what_it_just_started<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let unlimited = unlimited_running(backend, 2, Duration::from_secs(30)).await?;
    let first = queued_at(&fixture, 1, None).await?;
    let second = queued_at(&fixture, 2, Some(3)).await?;
    let third = queued_at(&fixture, 3, Some(3)).await?;
    let prober = prober(backend).await?;

    let taken = refs(&claim(backend, &prober, "one-claim", 5).await?);

    assert!(
        same_attempts(&taken, &[unicast_attempt(first.call_id, 1)]),
        "two attempts run and a limit of three: the claim takes the unlimited call, which makes three run, and the limited calls behind it find no place: {taken:?}"
    );
    assert_eq!(running_in_group(backend).await?, 3);
    backend
        .complete(&first_of(&unlimited, 0)?, ok_result("done"), Next::Final)
        .await?;
    let after_an_end = refs(&claim(backend, &prober, "after-an-end", 5).await?);
    assert!(
        same_attempts(&after_an_end, &[unicast_attempt(second.call_id, 1)]),
        "an end frees one place, which the older limited call takes: {after_an_end:?}"
    );
    assert_eq!(
        claim(backend, &prober, "then-full", 5).await?.len(),
        0,
        "the younger limited call ({}) still finds the group full",
        third.call_id
    );
    Ok(())
}

pub async fn f479_one_claim_that_takes_a_limited_call_an_unlimited_one_and_a_limited_one_counts_all_it_started<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    unlimited_running(backend, 1, Duration::from_secs(30)).await?;
    let first = queued_at(&fixture, 1, Some(3)).await?;
    let second = queued_at(&fixture, 2, None).await?;
    let third = queued_at(&fixture, 3, Some(3)).await?;
    let prober = prober(backend).await?;

    let taken = refs(&claim(backend, &prober, "one-claim", 5).await?);

    assert!(
        same_attempts(
            &taken,
            &[
                unicast_attempt(first.call_id, 1),
                unicast_attempt(second.call_id, 1)
            ]
        ),
        "one runs and a limit of three: the claim takes the limited call and the unlimited one behind it, which make three run, and the last limited call finds no place: {taken:?}"
    );
    assert_eq!(running_in_group(backend).await?, 3);
    assert_eq!(
        claim(backend, &prober, "then-full", 5).await?.len(),
        0,
        "the last limited call ({}) still finds the group full",
        third.call_id
    );
    Ok(())
}

pub async fn f480_claims_for_unlimited_and_limited_calls_of_one_op_in_parallel_never_pass_the_limit<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    const CLAIMERS: usize = 20;
    const UNLIMITED_QUEUED: usize = 10;
    const LIMIT: u32 = 5;
    const RUNNING_BEFORE: u32 = 3;
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    unlimited_running(backend, RUNNING_BEFORE, Duration::from_secs(30)).await?;
    let mut unlimited_calls = Vec::new();
    let mut at = 0_u32;
    for _ in 0..UNLIMITED_QUEUED {
        at += 1;
        unlimited_calls.push(queued_at(&fixture, at, None).await?.call_id);
        at += 1;
        queued_at(&fixture, at, Some(LIMIT)).await?;
    }
    let mut responders = Vec::new();
    for number in 0..CLAIMERS {
        responders.push(
            super::group_concurrency::responder(
                backend,
                &format!("mixed-session-{number}"),
                GROUP,
                &[place()],
            )
            .await?,
        );
    }

    let claims = concurrently(
        responders
            .iter()
            .enumerate()
            .map(|(number, responder)| {
                backend.claim_invocations(claim_request(responder, &format!("mixed-{number}"), 1))
            })
            .collect(),
    )
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;

    let taken: Vec<AttemptRef> = claims
        .iter()
        .flat_map(|claimed| refs(&claimed.invocations))
        .collect();
    let unlimited_taken = taken
        .iter()
        .filter(|attempt| unlimited_calls.contains(&attempt.call_id))
        .count();
    let limited_taken = taken.len() - unlimited_taken;
    assert_eq!(
        distinct(&taken),
        taken.len(),
        "each invocation is taken once"
    );
    assert_eq!(
        unlimited_taken, UNLIMITED_QUEUED,
        "nothing limits an unlimited call: every one is taken, whichever claim comes first"
    );
    assert_eq!(
        limited_taken, 1,
        "the queue order puts every unlimited call first, so the limit leaves exactly one place to a limited call, in every serialization: {limited_taken} limited calls were taken"
    );
    assert_eq!(
        running_in_group(backend).await?,
        u64::try_from(taken.len()).unwrap_or(u64::MAX) + u64::from(RUNNING_BEFORE),
        "every attempt taken runs"
    );
    Ok(())
}

pub async fn f493_an_attempt_whose_call_is_gone_counts_as_a_member_until_its_lease_lapses<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let held = unlimited_running(backend, 2, SHORT_LEASE).await?;
    let kept = unlimited_running(backend, 1, Duration::from_secs(300)).await?;
    assert_eq!(running_in_group(backend).await?, 3, "three attempts run");

    for attempt in held.iter().chain(&kept) {
        factory
            .lose_call(backend.inner(), &attempt.call_id)
            .await
            .map_err(|source| ConformanceError::Factory { source })?;
    }
    assert_eq!(
        running_in_group(backend).await?,
        3,
        "a member count reads the leases, not the calls: attempts whose calls are gone count while their leases hold"
    );

    fixture
        .clock()
        .set(later(conformance_start(), SHORT_LEASE + SECOND))?;
    assert_eq!(
        running_in_group(backend).await?,
        1,
        "the attempts whose leases lapsed count no more, the one whose lease holds still does"
    );
    Ok(())
}
