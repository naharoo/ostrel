//! Group concurrency: the attempts of an op running in one group are bounded by the limit the call's policy
//! carries, exactly, across parallel claimers; the unassigned queue any allowed group claims from; and the set of
//! running attempts that returns to what is truly running whenever an attempt ends.

use crate::conformance::samples::SampleDeadline as _;
use std::collections::HashSet;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{AttemptRef, GroupName, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, OutcomeCode};
use ostrel_proto::ostrel::internal::v1::policy_snapshot::GroupLimits;
use ostrel_values::{NodeId, Ts};

use super::dedup::concurrently;
use super::events::next_event;
use super::quotas::{admit_under, slots, throttled};
use super::retrying::{
    SHORT_LEASE, TimedOut, attempt_of, attempt_of_moved, branch_of, by_id, cancel_request, fail,
    lost, of_attempt, queue_expired, run_leased, timed_out_for_retry,
};
use super::samples::{
    ATTEMPT_LEASE_TTL, attempt_span_id, claim_request, dispatch_to, group, later, new_call, nobody,
    op, redelivery_until, registration, session, timeout_from_start_to, unicast_attempt,
};
use super::scenarios::{
    GROUP, app_error, attempt_outcome, call_outcome, call_with_timers, decided, ok_result,
    record_of, run,
};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::types::{
    Admission, AttemptPhase, AttemptProgress, AttemptResult, CallState, CancelResult, Channel,
    ClaimId, Completion, DispatchSpec, Event, ExpiryKind, Invocation, MAX_BACKEND_TIME_MICROS,
    NewCall, Next, QueueGroup, Registration, Resolve, ResolveReason, ResolveTarget, Target,
    Transition,
};
use crate::{Backend, BackendError};

const SECOND: Duration = Duration::from_secs(1);
/// The attempt timeout and the progress interval of the calls that time out.
const TIMER: Duration = Duration::from_secs(10);

pub(super) fn place() -> OpId {
    op("acme.orders.v1.Orders/Place")
}

pub(super) fn amend() -> OpId {
    op("acme.orders.v1.Orders/Amend")
}

fn limits(default_limit: Option<u32>, per_group: &[(&str, u32)]) -> GroupLimits {
    GroupLimits {
        default_limit,
        per_group: per_group
            .iter()
            .map(|(name, limit)| ((*name).to_owned(), *limit))
            .collect(),
    }
}

#[expect(
    clippy::expect_used,
    reason = "a sample call always has a policy snapshot"
)]
fn with_limits(mut call: NewCall, limits: GroupLimits) -> NewCall {
    call.record
        .policy
        .as_mut()
        .expect("a sample call always has a policy snapshot")
        .group_max_in_flight = Some(limits);
    call
}

/// A new call of `op` admitted at `at` whose groups each run at most `limit` of its attempts.
pub(super) fn limited(op: &OpId, at: Ts, limit: u32) -> NewCall {
    with_limits(new_call(op, at), limits(Some(limit), &[]))
}

pub(super) async fn limited_now<B: Backend>(
    backend: &FaultyBackend<B>,
    op: &OpId,
    limit: u32,
) -> Result<NewCall, ConformanceError> {
    Ok(limited(op, backend.now().await?, limit))
}

/// Admits `call` and queues it for `group_name` until its deadline.
pub(super) async fn queued_in<B: Backend>(
    backend: &FaultyBackend<B>,
    call: &NewCall,
    group_name: &str,
) -> Result<(), ConformanceError> {
    backend.admit(call.clone()).await?;
    let queued = backend
        .dispatch(
            &call.call_id,
            dispatch_to(&group(group_name), call.deadline()),
        )
        .await?;
    assert!(
        matches!(queued, Transition::Applied(_)),
        "the call is queued: {queued:?}"
    );
    Ok(())
}

/// Admits `call` and queues it in its op's unassigned queue until its deadline.
pub(super) async fn queued_unassigned<B: Backend>(
    backend: &FaultyBackend<B>,
    call: &NewCall,
    allowed_groups: Option<Vec<GroupName>>,
) -> Result<(), ConformanceError> {
    backend.admit(call.clone()).await?;
    let queued = backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                target: Target::Unassigned {
                    span_id: attempt_span_id(),
                    allowed_groups,
                },
                ..dispatch_to(&group(GROUP), call.deadline())
            },
        )
        .await?;
    assert!(
        matches!(queued, Transition::Applied(_)),
        "the call is queued in the unassigned queue: {queued:?}"
    );
    Ok(())
}

/// A responder of `ops` in `group_name`, in a Session of its own.
pub(super) async fn responder<B: Backend>(
    backend: &FaultyBackend<B>,
    session_name: &str,
    group_name: &str,
    ops: &[OpId],
) -> Result<Registration, ConformanceError> {
    let responder = registration(
        &session(session_name),
        NodeId::generate(),
        &group(group_name),
        ops,
    );
    backend.register(responder.clone()).await?;
    Ok(responder)
}

pub(super) async fn claim<B: Backend>(
    backend: &FaultyBackend<B>,
    responder: &Registration,
    claim_id: &str,
    max: u32,
) -> Result<Vec<Invocation>, ConformanceError> {
    Ok(backend
        .claim_invocations(claim_request(responder, claim_id, max))
        .await?
        .invocations)
}

pub(super) fn refs(invocations: &[Invocation]) -> Vec<AttemptRef> {
    invocations
        .iter()
        .map(|invocation| invocation.attempt_ref.clone())
        .collect()
}

pub(super) fn distinct(attempts: &[AttemptRef]) -> usize {
    attempts.iter().collect::<HashSet<_>>().len()
}

fn first_of(call: &NewCall) -> AttemptRef {
    unicast_attempt(call.call_id, 1)
}

pub(super) async fn finish<B: Backend>(
    backend: &FaultyBackend<B>,
    attempt: &AttemptRef,
) -> Result<(), ConformanceError> {
    let done = backend
        .complete(attempt, ok_result("done"), Next::Final)
        .await?;
    assert!(
        matches!(done, Completion::Accepted { is_final: true, .. }),
        "a result of a running attempt wins: {done:?}"
    );
    Ok(())
}

/// Queues a new call of `op` limited to `limit` in `group_name`, then has `probe` claim up to `max` invocations:
/// the attempts it was given.
async fn probe<B: Backend>(
    backend: &FaultyBackend<B>,
    probe: &Registration,
    op: &OpId,
    limit: u32,
    claim_id: &str,
    max: u32,
) -> Result<Vec<AttemptRef>, ConformanceError> {
    let call = limited_now(backend, op, limit).await?;
    queued_in(backend, &call, GROUP).await?;
    Ok(refs(&claim(backend, probe, claim_id, max).await?))
}

pub async fn f28_group_max_in_flight_is_enforced_exactly_across_parallel_claimers<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    const CLAIMERS: usize = 50;
    const LIMIT: u32 = 3;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let calls = {
        let mut calls = Vec::new();
        for _ in 0..10 {
            let call = limited_now(backend, &place(), LIMIT).await?;
            queued_in(backend, &call, GROUP).await?;
            calls.push(call);
        }
        calls
    };
    let mut responders = Vec::new();
    for number in 0..CLAIMERS {
        responders.push(responder(backend, &format!("session-{number}"), GROUP, &[place()]).await?);
    }

    let claims = concurrently(
        responders
            .iter()
            .enumerate()
            .map(|(number, responder)| {
                backend.claim_invocations(claim_request(responder, &format!("claim-{number}"), 1))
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
        (3, 3),
        "{CLAIMERS} parallel claimers take exactly the limit of {LIMIT}, each invocation once"
    );
    assert!(
        taken
            .iter()
            .all(|attempt| calls.iter().any(|call| call.call_id == attempt.call_id)),
        "and what they take are the queued calls"
    );

    let other = responder(backend, "other-session", "other", &[place()]).await?;
    for _ in 0..5 {
        let call = limited_now(backend, &place(), LIMIT).await?;
        queued_in(backend, &call, "other").await?;
    }
    assert_eq!(
        claim(backend, &other, "other-claim", 10).await?.len(),
        3,
        "the limit is the group's: another group of the op is not held by the first group being full"
    );

    let late = responder(backend, "late-session", GROUP, &[place()]).await?;
    assert_eq!(
        claim(backend, &late, "late-claim", 10).await?,
        Vec::new(),
        "a full group claims nothing more while its attempts run"
    );
    let first = taken.first().cloned().ok_or(ConformanceError::Setup {
        what: "the claimers took an attempt",
    })?;
    finish(backend, &first).await?;
    assert_eq!(
        claim(backend, &late, "late-claim-after-an-end", 10)
            .await?
            .len(),
        1,
        "an attempt that ended frees exactly one place"
    );

    let overriding = || {
        with_limits(
            new_call(&amend(), conformance_start()),
            limits(Some(5), &[(GROUP, 2)]),
        )
    };
    for _ in 0..4 {
        queued_in(backend, &overriding(), GROUP).await?;
        queued_in(backend, &overriding(), "elsewhere").await?;
    }
    let amender = responder(backend, "amender-session", GROUP, &[amend()]).await?;
    assert_eq!(
        claim(backend, &amender, "amender-claim", 10).await?.len(),
        2,
        "a limit of the group overrides the default limit"
    );
    let elsewhere = responder(backend, "amender-elsewhere", "elsewhere", &[amend()]).await?;
    assert_eq!(
        claim(backend, &elsewhere, "elsewhere-claim", 10)
            .await?
            .len(),
        4,
        "a group without an override runs as many as there are queued, up to the default limit"
    );
    Ok(())
}

pub async fn f91_two_ops_of_one_registration_are_limited_each_by_its_own_limit<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    for _ in 0..3 {
        let call = limited_now(backend, &place(), 1).await?;
        queued_in(backend, &call, GROUP).await?;
    }
    for _ in 0..5 {
        let call = limited_now(backend, &amend(), 3).await?;
        queued_in(backend, &call, GROUP).await?;
    }
    let both = responder(backend, "both-session", GROUP, &[place(), amend()]).await?;

    let taken = claim(backend, &both, "claim-1", 10).await?;
    let by_op = |taken: &[Invocation], wanted: &OpId| {
        taken
            .iter()
            .filter(|invocation| invocation.op == *wanted)
            .count()
    };
    assert_eq!(
        (by_op(&taken, &place()), by_op(&taken, &amend())),
        (1, 3),
        "one registration of two ops takes each up to its own limit"
    );

    let placed = taken
        .iter()
        .find(|invocation| invocation.op == place())
        .map(|invocation| invocation.attempt_ref.clone())
        .ok_or(ConformanceError::Setup {
            what: "the registration claimed an attempt of the first op",
        })?;
    finish(backend, &placed).await?;
    let taken = claim(backend, &both, "claim-2", 10).await?;
    assert_eq!(
        (by_op(&taken, &place()), by_op(&taken, &amend())),
        (1, 0),
        "an attempt of one op that ended frees a place of that op only"
    );
    Ok(())
}

/// A group of one place whose only attempt is claimed, and a responder that probes the group for the next.
struct Full {
    running: super::scenarios::Running,
    prober: Registration,
}

async fn full_group<B: Backend>(
    fixture: &ConformanceFixture<B>,
    call: NewCall,
) -> Result<Full, ConformanceError> {
    full_group_leased(fixture, call, ATTEMPT_LEASE_TTL).await
}

async fn full_group_leased<B: Backend>(
    fixture: &ConformanceFixture<B>,
    call: NewCall,
    lease: Duration,
) -> Result<Full, ConformanceError> {
    let running = run_leased(fixture, call, lease).await?;
    let prober = responder(fixture.backend(), "prober-session", GROUP, &[place()]).await?;
    let full = Full { running, prober };
    full.assert_full(fixture.backend(), "while the attempt runs", "probe-running")
        .await?;
    Ok(full)
}

impl Full {
    fn attempt(&self) -> AttemptRef {
        self.running.attempt()
    }

    async fn assert_full<B: Backend>(
        &self,
        backend: &FaultyBackend<B>,
        what: &str,
        claim_id: &str,
    ) -> Result<(), ConformanceError> {
        assert_eq!(
            probe(backend, &self.prober, &place(), 1, claim_id, 5).await?,
            Vec::new(),
            "{what}: the group is at its limit and claims nothing"
        );
        Ok(())
    }

    /// The group has room for exactly one more attempt, which a new call takes.
    async fn assert_room_for_one<B: Backend>(
        &self,
        backend: &FaultyBackend<B>,
        what: &str,
        claim_id: &str,
    ) -> Result<(), ConformanceError> {
        let taken = claim(backend, &self.prober, claim_id, 5).await?;
        assert_eq!(
            taken.len(),
            1,
            "{what}: the group has exactly one place free: {taken:?}"
        );
        Ok(())
    }
}

fn stop_with(code: OutcomeCode) -> Next {
    Next::Stop {
        pending_outcome: decided(code, ""),
    }
}

pub async fn f71_the_group_in_flight_set_returns_to_what_runs_after_every_end_of_an_attempt<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    f71_after_a_retry(factory).await?;
    f71_after_a_redelivery(factory).await?;
    f71_while_stopping_for_a_retry(factory).await?;
    f71_after_the_stop_grace(factory).await?;
    f71_after_a_missed_progress_report(factory).await?;
    f71_after_a_lost_lease(factory).await?;
    f71_after_a_win_over_a_stopping_attempt(factory).await?;
    super::broadcast::f71_after_the_ends_of_a_branch(factory).await?;
    Ok(())
}

async fn f71_after_a_retry<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let retry_at = later(conformance_start(), Duration::from_secs(2));

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = limited_now(backend, &place(), 1).await?;
    let full = full_group(&fixture, call).await?;
    backend
        .complete(&full.attempt(), app_error(true), Next::RetryAt(retry_at))
        .await?;
    full.assert_room_for_one(backend, "after a retry ended the attempt", "after-retry")
        .await?;

    Ok(())
}

async fn f71_after_a_redelivery<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = limited_now(backend, &place(), 1).await?;
    let full = full_group(&fixture, call.clone()).await?;
    backend
        .complete(
            &full.attempt(),
            app_error(true),
            redelivery_until(call.deadline()),
        )
        .await?;
    let taken = claim(backend, &full.prober, "after-redelivery", 5).await?;
    assert_eq!(
        taken.len(),
        1,
        "after a redelivery the group has exactly one place free, whichever queued invocation takes it: {taken:?}"
    );
    assert_eq!(
        claim(backend, &full.prober, "after-redelivery-again", 5).await?,
        Vec::new(),
        "and it is full again"
    );

    Ok(())
}

async fn f71_while_stopping_for_a_retry<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let retry_at = later(conformance_start(), Duration::from_secs(2));

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = call_with_timers(backend, &place(), Some(10_000), None).await?;
    let call = with_limits(call, limits(Some(1), &[]));
    let full = full_group(&fixture, call).await?;
    fixture.clock().set(later(conformance_start(), TIMER))?;
    let stopped = backend
        .resolve(super::retrying::timed_out(
            &full.attempt(),
            Next::StopAndRetryAt(retry_at),
        ))
        .await?;
    assert!(matches!(stopped, Transition::Applied(_)), "{stopped:?}");
    full.assert_full(
        backend,
        "a stopping attempt holds its place until it ends",
        "stopping",
    )
    .await?;
    backend
        .complete(&full.attempt(), AttemptResult::Cancelled, Next::Final)
        .await?;
    full.assert_room_for_one(
        backend,
        "after the stopping attempt acknowledged the cancel",
        "after-ack",
    )
    .await?;

    Ok(())
}

async fn f71_after_the_stop_grace<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = call_with_timers(backend, &place(), Some(10_000), None).await?;
    let mut call = with_limits(call, limits(Some(1), &[]));
    call.record.stop_grace_ms = 5_000;
    let full = full_group(&fixture, call).await?;
    fixture.clock().set(later(conformance_start(), TIMER))?;
    backend
        .resolve(super::retrying::timed_out(
            &full.attempt(),
            stop_with(OutcomeCode::DeadlineExceeded),
        ))
        .await?;
    full.assert_full(
        backend,
        "an attempt stopped by its timeout",
        "timeout-stopping",
    )
    .await?;
    fixture
        .clock()
        .set(later(conformance_start(), TIMER + Duration::from_secs(5)))?;
    let ended = backend
        .resolve(Resolve {
            reason: ResolveReason::StopGraceExpired,
            target: ResolveTarget::Attempt(full.attempt()),
            next: Next::Final,
        })
        .await?;
    assert!(matches!(ended, Transition::Applied(_)), "{ended:?}");
    full.assert_room_for_one(
        backend,
        "after the stop grace ended the attempt",
        "after-grace",
    )
    .await?;

    Ok(())
}

async fn f71_after_a_missed_progress_report<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = call_with_timers(backend, &place(), None, Some(10_000)).await?;
    let call = with_limits(call, limits(Some(1), &[]));
    let full = full_group(&fixture, call).await?;
    fixture.clock().set(later(conformance_start(), TIMER))?;
    backend.resolve(of_progress_missed(&full.attempt())).await?;
    full.assert_full(
        backend,
        "an attempt stopped for a missed progress report",
        "progress-stopping",
    )
    .await?;
    backend
        .complete(&full.attempt(), AttemptResult::Cancelled, Next::Final)
        .await?;
    full.assert_room_for_one(backend, "after the stopped attempt ended", "after-progress")
        .await?;

    Ok(())
}

async fn f71_after_a_lost_lease<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = limited_now(backend, &place(), 1).await?;
    let full = full_group_leased(&fixture, call, SHORT_LEASE).await?;
    fixture
        .clock()
        .set(later(conformance_start(), SHORT_LEASE))?;
    backend.resolve(lost(&full.attempt(), Next::Final)).await?;
    full.assert_room_for_one(
        backend,
        "after the lease of the attempt ended it",
        "after-lease",
    )
    .await?;

    Ok(())
}

async fn f71_after_a_win_over_a_stopping_attempt<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = limited_now(backend, &place(), 2).await?;
    let stopped = timed_out_for_retry(
        &fixture,
        call,
        Duration::ZERO,
        Duration::from_secs(60),
        Duration::from_secs(2),
    )
    .await?;
    stopped.second_attempt_claimed(&fixture).await?;
    let prober = responder(backend, "prober-session", GROUP, &[place()]).await?;
    assert_eq!(
        probe(backend, &prober, &place(), 2, "both-live", 5).await?,
        Vec::new(),
        "a stopping attempt and the attempt that follows it hold two places"
    );
    finish(backend, &stopped.second()).await?;
    let call = limited_now(backend, &place(), 2).await?;
    queued_in(backend, &call, GROUP).await?;
    let call = limited_now(backend, &place(), 2).await?;
    queued_in(backend, &call, GROUP).await?;
    assert_eq!(
        claim(backend, &prober, "after-supersede", 5).await?.len(),
        2,
        "a win ends the attempt that stopped too, so both places are free"
    );
    Ok(())
}

fn of_progress_missed(attempt: &AttemptRef) -> Resolve {
    Resolve {
        reason: ResolveReason::ProgressMissed,
        target: ResolveTarget::Attempt(attempt.clone()),
        next: stop_with(OutcomeCode::ResponderFailed),
    }
}

pub async fn f30_the_unassigned_queue_is_claimable_by_any_group_once<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    const GROUPS: usize = 20;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&place(), conformance_start());
    backend.admit(call.clone()).await?;
    let mut queue_events = backend
        .subscribe(&[Channel::Queue {
            op: place(),
            group: QueueGroup::Unassigned,
        }])
        .await?;
    queued_unassigned(backend, &call, None).await?;
    assert_eq!(
        next_event(&mut queue_events).await?,
        Event::Enqueued {
            op: place(),
            group: QueueGroup::Unassigned,
        },
        "the unassigned queue of the op learns of the invocation"
    );
    assert_eq!(
        backend
            .call(&call.call_id)
            .await?
            .map(|record| record.state),
        Some(CallState::Queued),
        "the call is QUEUED"
    );

    let outsider = responder(backend, "outsider", "outsiders", &[amend()]).await?;
    assert_eq!(
        claim(backend, &outsider, "outsider-claim", 5).await?,
        Vec::new(),
        "a registration that does not serve the op is given nothing"
    );
    let mut responders = Vec::new();
    for number in 0..GROUPS {
        responders.push(
            responder(
                backend,
                &format!("session-{number}"),
                &format!("group-{number}"),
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
                backend.claim_invocations(claim_request(responder, &format!("claim-{number}"), 1))
            })
            .collect(),
    )
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;
    let winners: Vec<(usize, Vec<AttemptRef>)> = claims
        .iter()
        .enumerate()
        .map(|(number, claimed)| (number, refs(&claimed.invocations)))
        .filter(|(_, attempts)| !attempts.is_empty())
        .collect();
    assert_eq!(
        winners.len(),
        1,
        "{GROUPS} parallel claimers of different groups: exactly one is given the invocation: {winners:?}"
    );
    let (winner, attempts) = winners.into_iter().next().ok_or(ConformanceError::Setup {
        what: "one claimer was given the invocation",
    })?;
    assert_eq!(attempts, vec![first_of(&call)]);
    let branch = branch_of(backend, &call.call_id).await?;
    assert_eq!(
        attempt_of(&branch, 1).map(|attempt| attempt.group.to_string()),
        Some(format!("group-{winner}")),
        "the attempt runs in the group of the claimer"
    );

    let older = new_call(&place(), conformance_start());
    queued_unassigned(backend, &older, None).await?;
    let newer = new_call(&place(), conformance_start());
    queued_in(backend, &newer, "group-1").await?;
    let third = responder(backend, "third-session", "group-1", &[place()]).await?;
    assert_eq!(
        refs(&claim(backend, &third, "third-claim", 5).await?),
        vec![first_of(&older), first_of(&newer)],
        "a group's claim takes its own queue and the unassigned queue oldest first"
    );
    Ok(())
}

pub async fn f164_an_unassigned_invocation_with_allowed_groups_is_claimable_by_those_groups_only<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&place(), conformance_start());
    queued_unassigned(backend, &call, Some(vec![group("blue"), group("green")])).await?;
    let red = responder(backend, "red-session", "red", &[place()]).await?;
    assert_eq!(
        claim(backend, &red, "red-claim", 5).await?,
        Vec::new(),
        "a registration of a group that is not allowed is given nothing"
    );
    let green = responder(backend, "green-session", "green", &[place()]).await?;
    assert_eq!(
        refs(&claim(backend, &green, "green-claim", 5).await?),
        vec![first_of(&call)],
        "a registration of an allowed group is"
    );
    let branch = branch_of(backend, &call.call_id).await?;
    assert_eq!(
        attempt_of(&branch, 1).map(|attempt| attempt.group.clone()),
        Some(group("green")),
        "whichever allowed group is first runs the attempt"
    );
    Ok(())
}

pub async fn f165_an_unassigned_invocation_expires_ends_with_its_call_and_avoids_a_session_like_a_group_queue<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    f165_expiry(factory).await?;
    f165_deletion_with_the_call(factory).await?;
    f165_avoiding_a_session(factory).await?;
    f165_avoiding_a_session_for_a_second(factory).await?;
    Ok(())
}

async fn f165_expiry<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let queue_ttl = Duration::from_secs(5);

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&place(), conformance_start());
    backend.admit(call.clone()).await?;
    let queue_expires_at = later(conformance_start(), queue_ttl);
    backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                target: Target::Unassigned {
                    span_id: attempt_span_id(),
                    allowed_groups: None,
                },
                ..dispatch_to(&group(GROUP), queue_expires_at)
            },
        )
        .await?;
    let claimer = responder(backend, "claimer-session", "claimers", &[place()]).await?;
    fixture.clock().set(queue_expires_at)?;
    assert_eq!(
        claim(backend, &claimer, "at-expiry", 5).await?,
        Vec::new(),
        "an invocation whose queue expiry has come is not claimable"
    );
    let due = backend
        .claim_expired(
            ClaimId::generate(),
            ExpiryKind::Queue,
            10,
            Duration::from_secs(30),
        )
        .await?;
    assert_eq!(
        due.iter()
            .map(|expired| expired.subject().clone())
            .collect::<Vec<_>>(),
        vec![crate::types::ExpirySubject::Attempt(first_of(&call))],
        "its Queue entry is due, as for an invocation of a group queue"
    );
    let expired = backend
        .resolve(queue_expired(
            &first_of(&call),
            OutcomeCode::NoResponders,
            Next::Final,
        ))
        .await?;
    assert!(matches!(expired, Transition::Applied(_)), "{expired:?}");
    assert_eq!(
        record_of(backend, &call.call_id).await?.outcome,
        Some(call_outcome(
            call.call_id,
            OutcomeCode::NoResponders,
            Executed::No,
            1
        )),
        "the queue expiry completes the call with the outcome the core decided"
    );

    Ok(())
}

async fn f165_deletion_with_the_call<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&place(), conformance_start());
    queued_unassigned(backend, &call, None).await?;
    let cancelled = backend
        .cancel(by_id(call.call_id), cancel_request())
        .await?;
    assert!(
        matches!(cancelled, CancelResult::Finished { .. }),
        "a call nobody claimed is cancelled at once: {cancelled:?}"
    );
    let claimer = responder(backend, "claimer-session", "claimers", &[place()]).await?;
    assert_eq!(
        claim(backend, &claimer, "after-cancel", 5).await?,
        Vec::new(),
        "an invocation is deleted when its call ends"
    );

    Ok(())
}

async fn f165_avoiding_a_session<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&place(), conformance_start());
    backend.admit(call.clone()).await?;
    backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                target: Target::Unassigned {
                    span_id: attempt_span_id(),
                    allowed_groups: None,
                },
                avoid_session: Some(session("avoided-session")),
                ..dispatch_to(&group(GROUP), call.deadline())
            },
        )
        .await?;
    let avoided = responder(backend, "avoided-session", "avoiders", &[place()]).await?;
    assert_eq!(
        claim(backend, &avoided, "at-once", 5).await?,
        Vec::new(),
        "the avoided Session is skipped while the invocation is new, whatever its group"
    );
    let other = responder(backend, "other-session", "avoiders", &[place()]).await?;
    assert_eq!(
        refs(&claim(backend, &other, "other", 5).await?),
        vec![first_of(&call)],
        "another Session of the same group is given it at once"
    );

    Ok(())
}

async fn f165_avoiding_a_session_for_a_second<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&place(), conformance_start());
    backend.admit(call.clone()).await?;
    backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                target: Target::Unassigned {
                    span_id: attempt_span_id(),
                    allowed_groups: None,
                },
                avoid_session: Some(session("avoided-session")),
                ..dispatch_to(&group(GROUP), call.deadline())
            },
        )
        .await?;
    let avoided = responder(backend, "avoided-session", "avoiders", &[place()]).await?;
    fixture.clock().set(later(conformance_start(), SECOND))?;
    assert_eq!(
        refs(&claim(backend, &avoided, "after-a-second", 5).await?),
        vec![first_of(&call)],
        "the avoided Session is given it once it is a second old"
    );
    Ok(())
}

pub async fn f166_a_group_claims_from_the_unassigned_queue_up_to_its_own_limit<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut calls = Vec::new();
    for _ in 0..4 {
        let call = with_limits(
            new_call(&place(), conformance_start()),
            limits(Some(1), &[("wide", 2)]),
        );
        queued_unassigned(backend, &call, None).await?;
        calls.push(call);
    }
    let narrow = responder(backend, "narrow-session", "narrow", &[place()]).await?;
    let wide = responder(backend, "wide-session", "wide", &[place()]).await?;

    let by_narrow = refs(&claim(backend, &narrow, "narrow-claim", 4).await?);
    let by_wide = refs(&claim(backend, &wide, "wide-claim", 4).await?);
    assert_eq!(
        (by_narrow.len(), by_wide.len()),
        (1, 2),
        "each group takes from the unassigned queue up to the limit it has: {by_narrow:?} {by_wide:?}"
    );
    assert_eq!(
        distinct(&[by_narrow.clone(), by_wide.clone()].concat()),
        3,
        "and no invocation is given twice"
    );
    assert_eq!(
        claim(backend, &narrow, "narrow-again", 4).await?,
        Vec::new(),
        "a group at its limit leaves the invocation that is left to a group that has room"
    );
    let spare = responder(backend, "spare-session", "spare", &[place()]).await?;
    assert_eq!(
        claim(backend, &spare, "spare-claim", 4).await?.len(),
        1,
        "and a third group takes it"
    );
    Ok(())
}

pub async fn f167_admit_rejects_a_group_limit_it_cannot_enforce<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let rejected = [
        limits(Some(0), &[]),
        limits(None, &[(GROUP, 0)]),
        limits(Some(2), &[("not a group", 1)]),
    ];
    for refused in rejected {
        let call = with_limits(new_call(&place(), conformance_start()), refused.clone());
        let answer = backend.admit(call.clone()).await;
        assert!(
            matches!(answer, Err(BackendError::Invalid { .. })),
            "{refused:?} is invalid, got {answer:?}"
        );
        assert_eq!(
            backend.call(&call.call_id).await?,
            None,
            "a refused admit writes no call"
        );
    }
    let call = with_limits(
        new_call(&place(), conformance_start()),
        limits(None, &[(GROUP, 1)]),
    );
    assert!(
        matches!(backend.admit(call).await?, Admission::Admitted { .. }),
        "a limit of one for a group is a limit"
    );
    Ok(())
}

pub async fn f168_a_claim_sent_again_holds_one_place_and_an_end_executed_twice_frees_one<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    f168_a_claim_sent_again(factory).await?;
    f168_an_attempt_ended_twice(factory).await?;
    f168_a_result_sent_again(factory).await?;
    Ok(())
}

async fn f168_a_claim_sent_again<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    for _ in 0..5 {
        let call = limited_now(backend, &place(), 2).await?;
        queued_in(backend, &call, GROUP).await?;
    }
    let first = responder(backend, "first-session", GROUP, &[place()]).await?;
    let request = claim_request(&first, "the-claim", 1);
    let sends = concurrently(
        (0..20)
            .map(|_| backend.claim_invocations(request.clone()))
            .collect(),
    )
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;
    let given: HashSet<AttemptRef> = sends
        .iter()
        .flat_map(|claimed| refs(&claimed.invocations))
        .collect();
    assert_eq!(
        (
            given.len(),
            sends.iter().all(|claimed| claimed.invocations.len() == 1)
        ),
        (1, true),
        "a claim whose answer was lost and is sent again is given the same invocation each time"
    );
    let second = responder(backend, "second-session", GROUP, &[place()]).await?;
    assert_eq!(
        claim(backend, &second, "another-claim", 5).await?.len(),
        1,
        "the claim sent twenty times holds one place of the two"
    );

    Ok(())
}

async fn f168_an_attempt_ended_twice<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut attempts = Vec::new();
    for number in 0..2 {
        let call = limited_now(backend, &place(), 2).await?;
        queued_in(backend, &call, GROUP).await?;
        let holder = responder(backend, &format!("session-{number}"), GROUP, &[place()]).await?;
        attempts.extend(refs(
            &claim(backend, &holder, &format!("claim-{number}"), 1).await?,
        ));
    }
    let Some(ended) = attempts.first().cloned() else {
        return Err(ConformanceError::Setup {
            what: "two attempts run",
        });
    };
    let failed = || {
        of_attempt(
            fail(OutcomeCode::ResponderFailed, "BOOM"),
            &ended,
            Next::Final,
        )
    };
    let first_end = backend.resolve(failed()).await?;
    assert!(matches!(first_end, Transition::Applied(_)), "{first_end:?}");
    assert_eq!(
        backend.resolve(failed()).await?,
        Transition::Stale,
        "an end sent again finds the attempt ended"
    );
    for _ in 0..3 {
        let call = limited_now(backend, &place(), 2).await?;
        queued_in(backend, &call, GROUP).await?;
    }
    let prober = responder(backend, "prober-session", GROUP, &[place()]).await?;
    assert_eq!(
        claim(backend, &prober, "after-two-ends", 5).await?.len(),
        1,
        "the attempt that ended twice freed one place, not two"
    );

    Ok(())
}

async fn f168_a_result_sent_again<F: BackendFactory>(factory: &F) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = limited_now(backend, &place(), 2).await?;
    let one = run(&fixture, call).await?;
    let other = limited_now(backend, &place(), 2).await?;
    let two = {
        let responder = responder(backend, "second-session", GROUP, &[place()]).await?;
        queued_in(backend, &other, GROUP).await?;
        claim(backend, &responder, "second-claim", 1).await?
    };
    assert_eq!(two.len(), 1, "a second attempt runs");
    let first_answer = backend
        .complete(&one.attempt(), ok_result("done"), Next::Final)
        .await?;
    let again = backend
        .complete(&one.attempt(), ok_result("done"), Next::Final)
        .await?;
    assert!(
        matches!(
            (&first_answer, &again),
            (
                Completion::Accepted { is_final: true, .. },
                Completion::Accepted { is_final: true, .. }
            )
        ),
        "a result sent again is answered as the first send was: {first_answer:?} {again:?}"
    );
    for _ in 0..3 {
        let call = limited_now(backend, &place(), 2).await?;
        queued_in(backend, &call, GROUP).await?;
    }
    let prober = responder(backend, "prober-session", GROUP, &[place()]).await?;
    assert_eq!(
        claim(backend, &prober, "after-the-result-twice", 5)
            .await?
            .len(),
        1,
        "a result accepted twice freed one place, not two"
    );
    Ok(())
}

pub async fn f169_an_attempt_whose_lease_has_passed_does_not_count_and_a_renewed_lease_does<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let renew = |running: &super::scenarios::Running| AttemptProgress {
        attempt_ref: running.attempt(),
        session_id: session("responder-session"),
        node_id: running.responder.node_id,
        lease_ttl: SHORT_LEASE,
        progress: None,
    };
    let halfway = later(conformance_start(), SHORT_LEASE / 2);
    let past_first_lease = later(conformance_start(), SHORT_LEASE + SECOND);

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = limited_now(backend, &place(), 1).await?;
    let running = run_leased(&fixture, call, SHORT_LEASE).await?;
    let waiting = responder(backend, "waiting-session", GROUP, &[place()]).await?;
    fixture.clock().set(halfway)?;
    assert_eq!(
        backend.progress(&[renew(&running)]).await?,
        vec![crate::types::AttemptState::Running],
        "the attempt renews its lease"
    );
    fixture.clock().set(past_first_lease)?;
    assert_eq!(
        probe(backend, &waiting, &place(), 1, "renewed", 5).await?,
        Vec::new(),
        "an attempt whose renewed lease has not passed counts, though its first lease has"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = limited_now(backend, &place(), 1).await?;
    let running = run_leased(&fixture, call, SHORT_LEASE).await?;
    let waiting = responder(backend, "waiting-session", GROUP, &[place()]).await?;
    assert_eq!(
        probe(backend, &waiting, &place(), 1, "while-leased", 5).await?,
        Vec::new(),
        "an attempt within its lease fills the group"
    );
    fixture.clock().set(past_first_lease)?;
    let taken = claim(backend, &waiting, "after-the-lease", 5).await?;
    assert_eq!(
        taken.len(),
        1,
        "an attempt whose lease has passed does not count, though no reaper has ended it and no sweep has run"
    );
    assert_eq!(
        backend.progress(&[renew(&running)]).await?,
        vec![crate::types::AttemptState::Gone],
        "a lease that has passed is not renewed"
    );

    let ended = backend
        .resolve(lost(&running.attempt(), Next::Final))
        .await?;
    assert!(matches!(ended, Transition::Applied(_)), "{ended:?}");
    let call = limited_now(backend, &place(), 1).await?;
    queued_in(backend, &call, GROUP).await?;
    assert_eq!(
        claim(backend, &waiting, "after-the-end", 5).await?,
        Vec::new(),
        "ending the attempt that did not count frees no place of the attempt that took its own"
    );
    let second = taken
        .first()
        .map(|invocation| invocation.attempt_ref.clone())
        .ok_or(ConformanceError::Setup {
            what: "the second attempt was claimed",
        })?;
    finish(backend, &second).await?;
    assert_eq!(
        claim(backend, &waiting, "after-both-ended", 5).await?.len(),
        1,
        "once it ended too, the group is empty and takes the call that waited"
    );
    Ok(())
}

pub async fn f170_a_time_beyond_the_backend_time_range_is_invalid_and_writes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let limit = Ts::try_from(MAX_BACKEND_TIME_MICROS).map_err(|_unrepresentable| {
        ConformanceError::Setup {
            what: "the end of the backend time range is a time",
        }
    })?;
    let beyond = Ts::try_from(MAX_BACKEND_TIME_MICROS + 1).map_err(|_unrepresentable| {
        ConformanceError::Setup {
            what: "a time past the end of the range is still a time",
        }
    })?;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut late = new_call(&place(), conformance_start());
    late.timeout = timeout_from_start_to(beyond);
    let answer = backend.admit(late.clone()).await;
    assert!(
        matches!(answer, Err(BackendError::Invalid { .. })),
        "a deadline beyond the range is invalid: {answer:?}"
    );
    assert_eq!(
        backend.call(&late.call_id).await?,
        None,
        "and the call was not made"
    );

    let mut last = new_call(&place(), conformance_start());
    last.timeout = timeout_from_start_to(limit);
    assert!(
        matches!(
            backend.admit(last.clone()).await?,
            Admission::Admitted { .. }
        ),
        "a deadline at the end of the range is valid"
    );
    let waited = backend.wait_one(&last.call_id, beyond, None).await;
    assert!(
        matches!(waited, Err(BackendError::Invalid { .. })),
        "a wait until beyond the range is invalid: {waited:?}"
    );
    let waited = backend.wait_one(&last.call_id, limit, None).await;
    assert!(
        matches!(waited, Ok(Transition::Applied(_))),
        "a wait until the end of the range is valid: {waited:?}"
    );

    let call = limited_now(backend, &place(), 1).await?;
    backend.admit(call.clone()).await?;
    let dispatched = backend
        .dispatch(&call.call_id, dispatch_to(&group(GROUP), beyond))
        .await;
    assert!(
        matches!(dispatched, Err(BackendError::Invalid { .. })),
        "a queue expiry beyond the range is invalid: {dispatched:?}"
    );
    assert_eq!(
        backend
            .call(&call.call_id)
            .await?
            .map(|record| record.state),
        Some(CallState::Admitted),
        "and the call stays admitted"
    );
    let dispatched = backend
        .dispatch(&call.call_id, dispatch_to(&group(GROUP), limit))
        .await?;
    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "a queue expiry at the end of the range is valid: {dispatched:?}"
    );
    Ok(())
}

pub async fn f171_the_next_attempt_ending_without_winning_while_an_older_one_stops_keeps_every_place_truthful<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    f171_case(factory, false).await?;
    f171_case(factory, true).await
}

async fn f171_case<F: BackendFactory>(
    factory: &F,
    redeliver: bool,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut call = limited_now(backend, &place(), 2).await?;
    call.quotas = vec![slots("per-client", "client-a", 1)];
    let stopped = timed_out_for_retry(
        &fixture,
        call,
        Duration::ZERO,
        Duration::from_secs(60),
        Duration::from_secs(2),
    )
    .await?;
    let second = stopped.second_attempt_claimed(&fixture).await?;
    let call_id = stopped.call_id();
    let now = backend.now().await?;
    let next = if redeliver {
        redelivery_until(stopped.running.call.deadline())
    } else {
        Next::RetryAt(later(now, Duration::from_secs(2)))
    };

    let ended = backend
        .complete(&second.attempt_ref, app_error(true), next)
        .await?;
    let Completion::Accepted { is_final, moved } = ended else {
        return Err(ConformanceError::Setup {
            what: "the next attempt's result is accepted",
        });
    };
    assert!(!is_final, "its end does not finish the call");
    assert_eq!(
        moved.attempts,
        vec![attempt_of_moved(
            place(),
            &second.attempt_ref,
            AttemptPhase::Running,
            AttemptPhase::Ended,
            Some(super::scenarios::with_declared_error(
                attempt_outcome(OutcomeCode::AppError, Executed::No),
                true
            ))
        )],
        "it ends only itself, whatever the continuation"
    );
    let branch = branch_of(backend, &call_id).await?;
    assert_eq!(
        (
            branch.state,
            branch.current_attempt.get(),
            attempt_of(&branch, 1).map(|attempt| attempt.ended_at.is_none()),
            branch.pending_outcome,
        ),
        (
            if redeliver {
                CallState::Queued
            } else {
                CallState::Backoff
            },
            3,
            Some(true),
            None
        ),
        "the continuation is applied and attempt 1 stays live, with no pending outcome (redeliver: {redeliver})"
    );

    let (_, throttled_by) = admit_under(backend, vec![slots("per-client", "client-a", 1)]).await?;
    assert_eq!(
        throttled_by,
        throttled("per-client", Duration::ZERO),
        "the call's concurrency place is held while its older attempt is live"
    );
    let prober = responder(backend, "prober-session", GROUP, &[place()]).await?;
    let taken = if redeliver {
        let probe_call = limited_now(backend, &place(), 2).await?;
        queued_in(backend, &probe_call, GROUP).await?;
        refs(&claim(backend, &prober, "probe", 5).await?)
    } else {
        probe(backend, &prober, &place(), 2, "probe", 5).await?
    };
    if redeliver {
        assert_eq!(
            taken,
            vec![unicast_attempt(call_id, 3)],
            "the redelivered attempt takes the one place the older attempt leaves free"
        );
    } else {
        assert_eq!(
            taken.len(),
            1,
            "the older attempt holds one place and the attempt that ended freed its own: {taken:?}"
        );
    }

    f171_older_attempt_wins(backend, &stopped, redeliver).await
}

async fn f171_older_attempt_wins<B: Backend>(
    backend: &FaultyBackend<B>,
    stopped: &TimedOut,
    redeliver: bool,
) -> Result<(), ConformanceError> {
    let call_id = stopped.call_id();
    let won = backend
        .complete(&stopped.first(), ok_result("late"), Next::Final)
        .await?;
    assert!(
        matches!(won, Completion::Accepted { is_final: true, .. }),
        "the older attempt can still win: {won:?}"
    );
    assert_eq!(
        record_of(backend, &call_id).await?.outcome,
        Some(call_outcome(
            call_id,
            OutcomeCode::Ok,
            Executed::Yes,
            if redeliver { 3 } else { 2 }
        )),
        "its OK is the result of the call"
    );
    let (_, freed) = admit_under(backend, vec![slots("per-client", "client-a", 1)]).await?;
    assert!(
        matches!(freed, Admission::Admitted { .. }),
        "the call's concurrency place is free once it ended: {freed:?}"
    );
    Ok(())
}

pub async fn f201_members_reports_how_many_attempts_of_the_op_run_in_each_group<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let idle = registration(
        &session("idle-session"),
        NodeId::generate(),
        &group("idle"),
        &[place()],
    );
    backend.register(idle).await?;
    let placed = run(&fixture, new_call(&place(), conformance_start())).await?;
    let amended = run(&fixture, new_call(&amend(), conformance_start())).await?;

    let running_of = |op: OpId| async move {
        Ok::<_, ConformanceError>(
            backend
                .members(&op, &nobody())
                .await?
                .into_iter()
                .map(|info| (info.group, info.live_registrations, info.running_attempts))
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(
        running_of(place()).await?,
        vec![(group(GROUP), 1, 1), (group("idle"), 1, 0)],
        "a group counts the attempts of the op that run in it, and a group with none counts none"
    );
    assert_eq!(
        running_of(amend()).await?,
        vec![(group(GROUP), 1, 1)],
        "another op's attempts in the same group are counted for that op only"
    );

    let cancelled = backend
        .cancel(by_id(placed.call_id()), cancel_request())
        .await?;
    assert!(
        matches!(cancelled, CancelResult::Stopping { .. }),
        "a cancel asks the running attempt to stop: {cancelled:?}"
    );
    let while_stopping = running_of(place()).await?;
    assert!(
        matches!(
            while_stopping.as_slice(),
            [(first, 1, running), (second, 1, 0)]
                if *first == group(GROUP) && *second == group("idle") && *running >= 1
        ),
        "an attempt that is stopping still runs, and a group never reports fewer running attempts than it has; \
         counting one too many only costs a skipped group: {while_stopping:?}"
    );

    backend
        .complete(&placed.attempt(), ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        running_of(place()).await?,
        vec![(group(GROUP), 1, 0), (group("idle"), 1, 0)],
        "an attempt that ended is no longer running"
    );
    assert_eq!(
        running_of(amend()).await?,
        vec![(group(GROUP), 1, 1)],
        "and the other op's attempt still is"
    );

    backend
        .complete(&amended.attempt(), ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        running_of(amend()).await?,
        vec![(group(GROUP), 1, 0)],
        "and so is the other op's once it ends"
    );
    Ok(())
}
