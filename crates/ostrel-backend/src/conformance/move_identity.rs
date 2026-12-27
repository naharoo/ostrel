//! What a move says whose it was: the op, exchange pattern and admission time of its call and the op and group
//! of each attempt it names, so that an observer counts a transition from its answer without reading the call
//! back. Every scenario admits at a time other than the start and uses an op, an exchange pattern and a group no
//! other conformance test does, so a Backend that answers a constant fails.

use std::time::Duration;
use crate::conformance::samples::SampleDeadline as _;

use ostrel_gateway_proto::identifiers::{AttemptRef, Branch, GroupName, OpId};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, OutcomeCode};
use ostrel_values::{NodeId, Ts};

use super::broadcast::broadcast_to;
use super::retrying::{by_id, cancel_request, number, of_attempt, of_call, queue_expired};
use super::samples::{
    ATTEMPT_LEASE_TTL, attempt_span_id, claim_request, dispatch_to, group, later, new_call, op,
    registration, session, unicast_attempt,
};
use super::scenarios::{app_error, decided, ok_result};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::Backend;
use crate::types::{
    AttemptPhase, AttemptResult, CancelResult, CollectRule, Completion, DispatchSpec, Moved,
    NewCall, Next, Registration, Resolve, ResolveReason, ResolveTarget, Target, Transition,
};

const ADMITTED_AFTER: Duration = Duration::from_secs(7);
const QUEUE_FOR: Duration = Duration::from_secs(5);
const WAIT_FOR: Duration = Duration::from_secs(10);
pub(super) const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(10);
const STOP_GRACE: Duration = Duration::from_secs(30);
pub(super) const RETRY_AFTER: Duration = Duration::from_secs(2);
const ELSEWHERE: &str = "billing-us";

/// Moves the injected clock forward by an amount no earlier step moved it by, before each transition, so that a
/// Backend that names the time of the transition in place of the time of admission is told apart at every step.
pub(super) struct Passing {
    steps: u64,
}

impl Passing {
    pub(super) fn new() -> Self {
        Self { steps: 0 }
    }

    pub(super) async fn on<B: Backend>(
        &mut self,
        fixture: &ConformanceFixture<B>,
    ) -> Result<(), ConformanceError> {
        self.steps += 1;
        let step = Duration::from_millis(100 * self.steps);
        fixture
            .clock()
            .set(later(fixture.backend().now().await?, step))?;
        Ok(())
    }
}

/// What every move of one call must name.
pub(super) struct Whose {
    op: OpId,
    exchange_pattern: ExchangePattern,
    pub(super) admitted_at: Ts,
    group: GroupName,
}

impl Whose {
    fn names_call(&self, what: &str, moved: &Moved) {
        assert_eq!(
            (
                &moved.call.op,
                moved.call.exchange_pattern,
                moved.call.admitted_at
            ),
            (&self.op, self.exchange_pattern, self.admitted_at),
            "{what}: the call"
        );
    }

    /// Asserts that `moved` names this call and, in each of its `attempts`, an attempt of this call in this group.
    fn is_named_by(&self, what: &str, moved: &Moved, attempts: usize) {
        self.names_call(what, moved);
        assert_eq!(
            moved.attempts.len(),
            attempts,
            "{what}: the attempts it names"
        );
        for attempt in &moved.attempts {
            assert_eq!(
                (&attempt.op, &attempt.group),
                (&self.op, &self.group),
                "{what}: an attempt"
            );
        }
    }
}

impl Whose {
    /// Asserts that `moved` names this call and exactly the `expected` attempts, each with the group it ran in and
    /// the phase it entered, whatever the order the Backend lists them in.
    fn names_attempts(
        &self,
        what: &str,
        moved: &Moved,
        expected: &[(&AttemptRef, &str, AttemptPhase)],
    ) {
        self.names_call(what, moved);
        assert_eq!(
            moved.attempts.len(),
            expected.len(),
            "{what}: the attempts it names"
        );
        for (attempt, group_name, entered) in expected {
            let named = moved
                .attempts
                .iter()
                .find(|named| &named.attempt == *attempt);
            assert_eq!(
                named.map(|named| (&named.op, &named.group, named.entered)),
                Some((&self.op, &group(group_name), *entered)),
                "{what}: the attempt {attempt:?}"
            );
        }
    }
}

pub(super) fn applied(transition: Transition) -> Result<Moved, ConformanceError> {
    match transition {
        Transition::Applied(moved) => Ok(moved),
        Transition::Stale => Err(ConformanceError::Setup {
            what: "the transition applies",
        }),
    }
}

pub(super) fn accepted(completion: Completion) -> Result<Moved, ConformanceError> {
    match completion {
        Completion::Accepted { moved, .. } => Ok(moved),
        Completion::AlreadyCompleted | Completion::Gone => Err(ConformanceError::Setup {
            what: "the result is accepted",
        }),
    }
}

pub(super) fn moved_by_cancel(result: CancelResult) -> Result<Moved, ConformanceError> {
    match result {
        CancelResult::Stopping { moved, .. } | CancelResult::Finished { moved, .. } => Ok(moved),
        CancelResult::NotFound => Err(ConformanceError::Setup {
            what: "the cancel finds the call",
        }),
    }
}

pub(super) fn invoices() -> OpId {
    op("acme.billing.v1.Invoices/Issue")
}

pub(super) const BILLING: &str = "billing-eu";

/// A call of [`invoices`] with the exchange pattern `pattern`, admitted at a time after the start.
pub(super) async fn admitted<B: Backend>(
    fixture: &ConformanceFixture<B>,
    pattern: ExchangePattern,
    broadcast: bool,
) -> Result<(NewCall, Whose), ConformanceError> {
    admitted_reporting_every(fixture, pattern, broadcast, None).await
}

/// [`admitted`] for a call whose responder is to report progress every `progress_interval`, if it is given one.
pub(super) async fn admitted_reporting_every<B: Backend>(
    fixture: &ConformanceFixture<B>,
    pattern: ExchangePattern,
    broadcast: bool,
    progress_interval: Option<Duration>,
) -> Result<(NewCall, Whose), ConformanceError> {
    let admitted_at = later(conformance_start(), ADMITTED_AFTER);
    fixture.clock().set(admitted_at)?;
    let mut call = new_call(&invoices(), admitted_at);
    call.record.exchange_pattern = pattern.into();
    call.record.stop_grace_ms = u64::try_from(STOP_GRACE.as_millis()).unwrap_or(u64::MAX);
    if let Some(policy) = call.record.policy.as_mut() {
        policy.attempt_timeout_ms = u64::try_from(ATTEMPT_TIMEOUT.as_millis()).ok();
        policy.progress_interval_ms =
            progress_interval.and_then(|interval| u64::try_from(interval.as_millis()).ok());
        if broadcast {
            policy.dispatch = Dispatch::Broadcast.into();
        }
    }
    fixture.backend().admit(call.clone()).await?;
    let whose = Whose {
        op: invoices(),
        exchange_pattern: pattern,
        admitted_at,
        group: group(BILLING),
    };
    Ok((call, whose))
}

pub(super) async fn responder_in<B: Backend>(
    backend: &FaultyBackend<B>,
    name: &str,
    group_name: &str,
) -> Result<Registration, ConformanceError> {
    let responder = registration(
        &session(&format!("{name}-session")),
        NodeId::generate(),
        &group(group_name),
        &[invoices()],
    );
    backend.register(responder.clone()).await?;
    Ok(responder)
}

/// Admits a call, queues it in [`BILLING`] and has a responder claim its first attempt.
pub(super) async fn running<B: Backend>(
    fixture: &ConformanceFixture<B>,
    pattern: ExchangePattern,
) -> Result<(NewCall, Whose, AttemptRef), ConformanceError> {
    running_reporting_every(fixture, pattern, None).await
}

/// [`running`] for a call whose responder is to report progress every `progress_interval`, if it is given one.
pub(super) async fn running_reporting_every<B: Backend>(
    fixture: &ConformanceFixture<B>,
    pattern: ExchangePattern,
    progress_interval: Option<Duration>,
) -> Result<(NewCall, Whose, AttemptRef), ConformanceError> {
    let backend = fixture.backend();
    let (call, whose) =
        admitted_reporting_every(fixture, pattern, false, progress_interval).await?;
    let responder = responder_in(backend, "billing", BILLING).await?;
    backend
        .dispatch(&call.call_id, dispatch_to(&group(BILLING), call.deadline()))
        .await?;
    let claimed = backend
        .claim_invocations(claim_request(&responder, "claim-billing", 1))
        .await?;
    if claimed.invocations.len() != 1 {
        return Err(ConformanceError::Setup {
            what: "the responder claims the queued call",
        });
    }
    let attempt = unicast_attempt(call.call_id, 1);
    Ok((call, whose, attempt))
}

pub async fn f245_a_move_names_the_op_pattern_and_admission_of_its_call_and_the_op_and_group_of_its_attempts<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_wait_a_dispatch_and_a_cancel_name_their_call(factory).await?;
    a_result_and_its_replay_name_their_call_and_attempt(factory).await?;
    a_resolution_names_its_call_and_attempt(factory).await?;
    a_late_result_names_the_group_its_attempt_ran_in_after_a_retry_in_another(factory).await?;
    a_result_with_a_retry_and_the_next_attempt_in_another_group_name_their_groups(factory).await?;
    a_cancel_of_a_call_no_responder_claimed_names_its_call(factory).await?;
    a_queue_expiry_with_a_retry_names_its_call(factory).await?;
    a_deadline_and_an_ended_stop_grace_name_the_attempt_they_stop_and_end(factory).await
}

async fn a_wait_a_dispatch_and_a_cancel_name_their_call<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, whose) = admitted(&fixture, ExchangePattern::RequestStream, false).await?;
    let id = call.call_id;
    let until = later(whose.admitted_at, WAIT_FOR);
    let mut time = Passing::new();

    time.on(&fixture).await?;
    let waited = applied(backend.wait_one(&id, until, None).await?)?;
    whose.is_named_by("a wait", &waited, 0);
    time.on(&fixture).await?;
    let waited_again = applied(backend.wait_one(&id, until, None).await?)?;
    whose.is_named_by("a wait sent again", &waited_again, 0);

    let responder = responder_in(backend, "billing", BILLING).await?;
    time.on(&fixture).await?;
    let dispatched = applied(
        backend
            .dispatch(&id, dispatch_to(&group(BILLING), call.deadline()))
            .await?,
    )?;
    whose.is_named_by("a dispatch", &dispatched, 0);
    time.on(&fixture).await?;
    backend
        .claim_invocations(claim_request(&responder, "claim-billing", 1))
        .await?;

    time.on(&fixture).await?;
    let stopping = moved_by_cancel(backend.cancel(by_id(id), cancel_request()).await?)?;
    whose.is_named_by("a cancel of a running call", &stopping, 1);
    time.on(&fixture).await?;
    let stopping_again = moved_by_cancel(backend.cancel(by_id(id), cancel_request()).await?)?;
    whose.is_named_by("a cancel sent again", &stopping_again, 1);

    time.on(&fixture).await?;
    let ended = accepted(
        backend
            .complete(
                &unicast_attempt(id, 1),
                AttemptResult::Cancelled,
                Next::Final,
            )
            .await?,
    )?;
    whose.is_named_by("the acknowledgement of the cancel", &ended, 1);
    time.on(&fixture).await?;
    let finished_again = moved_by_cancel(backend.cancel(by_id(id), cancel_request()).await?)?;
    whose.is_named_by("a cancel of a finished call", &finished_again, 0);
    Ok(())
}

async fn a_result_and_its_replay_name_their_call_and_attempt<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (_call, whose, attempt) = running(&fixture, ExchangePattern::StreamRequest).await?;
    let mut time = Passing::new();

    time.on(&fixture).await?;
    let first = accepted(
        backend
            .complete(&attempt, ok_result("done"), Next::Final)
            .await?,
    )?;
    whose.is_named_by("a result", &first, 1);
    time.on(&fixture).await?;
    let replay = accepted(
        backend
            .complete(&attempt, ok_result("done"), Next::Final)
            .await?,
    )?;
    whose.is_named_by("the same result sent again", &replay, 1);
    assert_eq!(
        (
            first.attempts.first().map(|attempt| attempt.entered),
            replay.attempts.first().map(|attempt| attempt.entered)
        ),
        (Some(AttemptPhase::Ended), Some(AttemptPhase::Ended))
    );
    Ok(())
}

async fn a_resolution_names_its_call_and_attempt<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (_call, whose, attempt) = running(&fixture, ExchangePattern::Channel).await?;
    fixture
        .clock()
        .set(later(backend.now().await?, ATTEMPT_LEASE_TTL))?;
    let lost = applied(
        backend
            .resolve(Resolve {
                reason: ResolveReason::AttemptLost,
                target: ResolveTarget::Attempt(attempt),
                next: Next::Final,
            })
            .await?,
    )?;
    whose.is_named_by("the loss of an attempt", &lost, 1);

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, whose) = admitted(&fixture, ExchangePattern::RequestStream, false).await?;
    let queue_expires_at = later(whose.admitted_at, QUEUE_FOR);
    backend
        .dispatch(
            &call.call_id,
            dispatch_to(&group(BILLING), queue_expires_at),
        )
        .await?;
    fixture.clock().set(queue_expires_at)?;
    let expired = applied(
        backend
            .resolve(Resolve {
                reason: ResolveReason::QueueExpired {
                    outcome: decided(OutcomeCode::NoResponders, ""),
                },
                target: ResolveTarget::Attempt(unicast_attempt(call.call_id, 1)),
                next: Next::Final,
            })
            .await?,
    )?;
    whose.is_named_by("a queue expiry", &expired, 0);
    Ok(())
}

async fn a_cancel_of_a_call_no_responder_claimed_names_its_call<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for queued in [false, true] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let (call, whose) = admitted(&fixture, ExchangePattern::Channel, false).await?;
        let mut time = Passing::new();
        if queued {
            time.on(&fixture).await?;
            backend
                .dispatch(&call.call_id, dispatch_to(&group(BILLING), call.deadline()))
                .await?;
        }
        time.on(&fixture).await?;
        let cancelled = moved_by_cancel(
            backend
                .cancel(by_id(call.call_id), cancel_request())
                .await?,
        )?;
        whose.is_named_by(
            if queued {
                "a cancel of a queued call"
            } else {
                "a cancel of an admitted call"
            },
            &cancelled,
            0,
        );
    }
    Ok(())
}

async fn a_queue_expiry_with_a_retry_names_its_call<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, whose) = admitted(&fixture, ExchangePattern::RequestStream, false).await?;
    let queue_expires_at = later(whose.admitted_at, QUEUE_FOR);
    backend
        .dispatch(
            &call.call_id,
            dispatch_to(&group(BILLING), queue_expires_at),
        )
        .await?;
    fixture.clock().set(queue_expires_at)?;
    let backing_off = applied(
        backend
            .resolve(queue_expired(
                &unicast_attempt(call.call_id, 1),
                OutcomeCode::NoResponders,
                Next::RetryAt(later(queue_expires_at, RETRY_AFTER)),
            ))
            .await?,
    )?;
    whose.is_named_by("a queue expiry with a retry", &backing_off, 0);
    Ok(())
}

async fn a_deadline_and_an_ended_stop_grace_name_the_attempt_they_stop_and_end<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, whose, attempt) = running(&fixture, ExchangePattern::Channel).await?;
    fixture.clock().set(call.deadline())?;
    let stopped = applied(
        backend
            .resolve(of_call(ResolveReason::Deadline, call.call_id, Next::Final))
            .await?,
    )?;
    whose.names_attempts(
        "the deadline of a running call",
        &stopped,
        &[(&attempt, BILLING, AttemptPhase::Stopping)],
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, whose, attempt) = running(&fixture, ExchangePattern::Channel).await?;
    let mut time = Passing::new();
    time.on(&fixture).await?;
    backend
        .cancel(by_id(call.call_id), cancel_request())
        .await?;
    fixture
        .clock()
        .set(later(backend.now().await?, STOP_GRACE))?;
    let ended = applied(
        backend
            .resolve(of_attempt(
                ResolveReason::StopGraceExpired,
                &attempt,
                Next::Final,
            ))
            .await?,
    )?;
    whose.names_attempts(
        "the end of the stop grace",
        &ended,
        &[(&attempt, BILLING, AttemptPhase::Ended)],
    );
    Ok(())
}

/// A call whose first attempt runs in [`BILLING`], with a responder in [`ELSEWHERE`] ready for a retry.
struct Retrying {
    call: NewCall,
    whose: Whose,
    elsewhere: Registration,
    first: AttemptRef,
    time: Passing,
}

async fn retrying<B: Backend>(
    fixture: &ConformanceFixture<B>,
) -> Result<Retrying, ConformanceError> {
    let (call, whose, first) = running(fixture, ExchangePattern::StreamRequest).await?;
    let elsewhere = responder_in(fixture.backend(), "billing-elsewhere", ELSEWHERE).await?;
    Ok(Retrying {
        call,
        whose,
        elsewhere,
        first,
        time: Passing::new(),
    })
}

impl Retrying {
    /// Moves time to the retry, dispatches the second attempt to [`ELSEWHERE`] and has its responder claim it.
    async fn second_attempt_claimed_elsewhere<B: Backend>(
        &mut self,
        fixture: &ConformanceFixture<B>,
        retry_at: Ts,
    ) -> Result<AttemptRef, ConformanceError> {
        let backend = fixture.backend();
        fixture.clock().set(retry_at)?;
        let dispatched = applied(
            backend
                .dispatch(
                    &self.call.call_id,
                    DispatchSpec {
                        attempt: number(2),
                        ..dispatch_to(&group(ELSEWHERE), self.call.deadline())
                    },
                )
                .await?,
        )?;
        self.whose
            .names_attempts("the dispatch of the retry", &dispatched, &[]);
        self.time.on(fixture).await?;
        let claimed = backend
            .claim_invocations(claim_request(&self.elsewhere, "claim-elsewhere", 1))
            .await?;
        if claimed.invocations.len() != 1 {
            return Err(ConformanceError::Setup {
                what: "the responder elsewhere claims the retry",
            });
        }
        self.time.on(fixture).await?;
        Ok(unicast_attempt(self.call.call_id, 2))
    }
}

async fn a_late_result_names_the_group_its_attempt_ran_in_after_a_retry_in_another<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut scene = retrying(&fixture).await?;
    let timed_out_at = later(backend.now().await?, ATTEMPT_TIMEOUT);
    fixture.clock().set(timed_out_at)?;
    let retry_at = later(timed_out_at, RETRY_AFTER);
    let stopped = applied(
        backend
            .resolve(of_attempt(
                ResolveReason::AttemptTimedOut,
                &scene.first,
                Next::StopAndRetryAt(retry_at),
            ))
            .await?,
    )?;
    scene.whose.names_attempts(
        "the timeout of the first attempt",
        &stopped,
        &[(&scene.first, BILLING, AttemptPhase::Stopping)],
    );

    let second = scene
        .second_attempt_claimed_elsewhere(&fixture, retry_at)
        .await?;
    let first = accepted(
        backend
            .complete(&scene.first, ok_result("late"), Next::Final)
            .await?,
    )?;
    scene.whose.names_attempts(
        "the late result of the first attempt, while the second runs elsewhere",
        &first,
        &[
            (&scene.first, BILLING, AttemptPhase::Ended),
            (&second, ELSEWHERE, AttemptPhase::Ended),
        ],
    );
    Ok(())
}

async fn a_result_with_a_retry_and_the_next_attempt_in_another_group_name_their_groups<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut scene = retrying(&fixture).await?;
    scene.time.on(&fixture).await?;
    let retry_at = later(backend.now().await?, RETRY_AFTER);
    let ended = accepted(
        backend
            .complete(&scene.first, app_error(true), Next::RetryAt(retry_at))
            .await?,
    )?;
    scene.whose.names_attempts(
        "a retryable error with a retry",
        &ended,
        &[(&scene.first, BILLING, AttemptPhase::Ended)],
    );

    let second = scene
        .second_attempt_claimed_elsewhere(&fixture, retry_at)
        .await?;
    let done = accepted(
        backend
            .complete(&second, ok_result("done"), Next::Final)
            .await?,
    )?;
    scene.whose.names_attempts(
        "the result of the retry",
        &done,
        &[(&second, ELSEWHERE, AttemptPhase::Ended)],
    );
    Ok(())
}

pub async fn f246_a_move_of_a_broadcast_names_the_group_of_the_branch_whose_attempt_it_names<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (call, whose) = admitted(&fixture, ExchangePattern::StreamRequest, true).await?;
    let id = call.call_id;
    let eu = responder_in(backend, "eu", "eu").await?;
    let us = responder_in(backend, "us", "us").await?;
    let mut time = Passing::new();

    time.on(&fixture).await?;
    let dispatched = applied(
        backend
            .dispatch(
                &id,
                broadcast_to(&["eu", "us"], Some(CollectRule::All), call.deadline()),
            )
            .await?,
    )?;
    whose.is_named_by("the dispatch of a Broadcast", &dispatched, 0);
    time.on(&fixture).await?;
    backend
        .claim_invocations(claim_request(&eu, "claim-eu", 1))
        .await?;
    time.on(&fixture).await?;
    backend
        .claim_invocations(claim_request(&us, "claim-us", 1))
        .await?;

    let eu_attempt = branch_attempt(id, "eu");
    time.on(&fixture).await?;
    let eu_ok = accepted(
        backend
            .complete(&eu_attempt, ok_result("eu"), Next::Final)
            .await?,
    )?;
    in_group("the result of the eu branch", &whose, "eu", &eu_ok);
    time.on(&fixture).await?;
    let eu_again = accepted(
        backend
            .complete(&eu_attempt, ok_result("eu"), Next::Final)
            .await?,
    )?;
    in_group("the same result sent again", &whose, "eu", &eu_again);

    time.on(&fixture).await?;
    let stopping = moved_by_cancel(backend.cancel(by_id(id), cancel_request()).await?)?;
    in_group(
        "a cancel of the branch still running",
        &whose,
        "us",
        &stopping,
    );
    time.on(&fixture).await?;
    let finished_again = moved_by_cancel(backend.cancel(by_id(id), cancel_request()).await?)?;
    whose.is_named_by("a cancel sent again", &finished_again, 0);
    a_collect_decided_by_one_branch_names_the_group_of_each_attempt_it_moves(factory).await?;
    a_deadline_names_the_group_of_each_branch_it_stops(factory).await?;
    a_retry_of_a_branch_names_the_call_it_dispatches_again(factory).await
}

async fn a_retry_of_a_branch_names_the_call_it_dispatches_again<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut time = Passing::new();
    let (call, whose) = broadcast_running(&fixture, CollectRule::All, &mut time).await?;
    let eu = branch_attempt(call.call_id, "eu");
    time.on(&fixture).await?;
    let retry_at = later(backend.now().await?, RETRY_AFTER);
    let backing_off = accepted(
        backend
            .complete(&eu, app_error(true), Next::RetryAt(retry_at))
            .await?,
    )?;
    whose.names_attempts(
        "a retryable error of one branch",
        &backing_off,
        &[(&eu, "eu", AttemptPhase::Ended)],
    );
    fixture.clock().set(retry_at)?;
    let dispatched = applied(
        backend
            .dispatch(
                &call.call_id,
                DispatchSpec {
                    attempt: number(2),
                    target: Target::Group {
                        span_id: attempt_span_id(),
                        branch: Branch::Group(group("eu")),
                        group: group("eu"),
                    },
                    ..dispatch_to(&group("eu"), call.deadline())
                },
            )
            .await?,
    )?;
    whose.names_attempts("the dispatch of the retry of a branch", &dispatched, &[]);
    Ok(())
}

/// A Broadcast with a running branch in `eu` and one in `us`.
pub(super) async fn broadcast_running<B: Backend>(
    fixture: &ConformanceFixture<B>,
    rule: CollectRule,
    time: &mut Passing,
) -> Result<(NewCall, Whose), ConformanceError> {
    let backend = fixture.backend();
    let (call, whose) = admitted(fixture, ExchangePattern::StreamRequest, true).await?;
    let eu = responder_in(backend, "eu", "eu").await?;
    let us = responder_in(backend, "us", "us").await?;
    time.on(fixture).await?;
    backend
        .dispatch(
            &call.call_id,
            broadcast_to(&["eu", "us"], Some(rule), call.deadline()),
        )
        .await?;
    time.on(fixture).await?;
    backend
        .claim_invocations(claim_request(&eu, "claim-eu", 1))
        .await?;
    time.on(fixture).await?;
    backend
        .claim_invocations(claim_request(&us, "claim-us", 1))
        .await?;
    Ok((call, whose))
}

async fn a_collect_decided_by_one_branch_names_the_group_of_each_attempt_it_moves<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut time = Passing::new();
    let (call, whose) = broadcast_running(&fixture, CollectRule::FirstOk, &mut time).await?;
    let eu = branch_attempt(call.call_id, "eu");
    let us = branch_attempt(call.call_id, "us");

    time.on(&fixture).await?;
    let decided = accepted(backend.complete(&eu, ok_result("eu"), Next::Final).await?)?;
    whose.names_attempts(
        "the first answer, which decides the collect",
        &decided,
        &[
            (&eu, "eu", AttemptPhase::Ended),
            (&us, "us", AttemptPhase::Stopping),
        ],
    );
    time.on(&fixture).await?;
    let acknowledged = accepted(
        backend
            .complete(&us, AttemptResult::Cancelled, Next::Final)
            .await?,
    )?;
    whose.names_attempts(
        "the acknowledgement of the stopped branch",
        &acknowledged,
        &[(&us, "us", AttemptPhase::Ended)],
    );
    Ok(())
}

async fn a_deadline_names_the_group_of_each_branch_it_stops<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut time = Passing::new();
    let (call, whose) = broadcast_running(&fixture, CollectRule::All, &mut time).await?;
    fixture.clock().set(call.deadline())?;
    let stopped = applied(
        backend
            .resolve(of_call(ResolveReason::Deadline, call.call_id, Next::Final))
            .await?,
    )?;
    whose.names_attempts(
        "the deadline",
        &stopped,
        &[
            (
                &branch_attempt(call.call_id, "eu"),
                "eu",
                AttemptPhase::Stopping,
            ),
            (
                &branch_attempt(call.call_id, "us"),
                "us",
                AttemptPhase::Stopping,
            ),
        ],
    );
    Ok(())
}

pub(super) fn branch_attempt(
    call_id: ostrel_gateway_proto::identifiers::CallId,
    name: &str,
) -> AttemptRef {
    AttemptRef {
        call_id,
        branch: Branch::Group(group(name)),
        attempt: unicast_attempt(call_id, 1).attempt,
    }
}

/// Like [`Whose::is_named_by`] for a move of exactly one attempt, of the branch `name`.
fn in_group(what: &str, whose: &Whose, name: &str, moved: &Moved) {
    let of_branch = Whose {
        op: whose.op.clone(),
        exchange_pattern: whose.exchange_pattern,
        admitted_at: whose.admitted_at,
        group: group(name),
    };
    of_branch.is_named_by(what, moved, 1);
}
