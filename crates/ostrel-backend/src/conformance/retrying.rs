//! Retries and redelivery: the attempt that ends into `BACKOFF` or back into the queue, the `RetryDue` entry that
//! dispatches the next attempt once, and the pre-claim outcomes that retry.

use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{
    AttemptNumber, AttemptRef, Branch, CallId, GroupName, OpId,
};
use ostrel_gateway_proto::ostrel::gateway::v1::{ExchangePattern, Executed, Outcome, OutcomeCode};
use ostrel_values::{NodeId, Ts};

use super::events::next_event;
use super::samples::{
    ATTEMPT_LEASE_TTL, claim_request, dispatch_to, earlier, group, later, new_call, op,
    redelivery_until, registration, session, subjects, unicast_attempt,
};
use super::scenarios::{
    CLAIM_TTL, GROUP, Running, attempt_outcome, call_outcome, decided, entries_due_for, ok_result,
    queue, record_of, run, with_declared_error,
};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::Backend;
use crate::types::{
    AttemptMove, AttemptPhase, AttemptRecord, BranchRecord, CallMove, CallSelector, CallState,
    CancelRequest, CancelResult, Channel, ClaimId, Completion, DispatchSpec, Event, ExpiryKind,
    ExpirySubject, Invocation, LedTo, Made, Moved, NewCall, Next, QueueGroup, Registration,
    Resolve, ResolveReason, ResolveTarget, Transition,
};

pub(super) const BACKOFF: Duration = Duration::from_secs(2);
pub(super) const SHORT_LEASE: Duration = Duration::from_secs(5);
pub(super) const ONE_MICROSECOND: Duration = Duration::from_micros(1);

pub(super) fn create() -> OpId {
    op("acme.orders.v1.Orders/Create")
}

/// A new call of [`create`] admitted at the Backend's time.
pub(super) async fn plain_call<B: Backend>(
    backend: &FaultyBackend<B>,
) -> Result<NewCall, ConformanceError> {
    Ok(new_call(&create(), backend.now().await?))
}

pub(super) fn number(attempt: u32) -> AttemptNumber {
    unicast_attempt(CallId::generate(), attempt).attempt
}

pub(super) fn dispatch_attempt(attempt: u32, queue_expires_at: Ts) -> DispatchSpec {
    DispatchSpec {
        attempt: number(attempt),
        ..dispatch_to(&group(GROUP), queue_expires_at)
    }
}

pub(super) fn of_attempt(reason: ResolveReason, attempt: &AttemptRef, next: Next) -> Resolve {
    Resolve {
        reason,
        target: ResolveTarget::Attempt(attempt.clone()),
        next,
    }
}

pub(super) fn of_call(reason: ResolveReason, call_id: CallId, next: Next) -> Resolve {
    Resolve {
        reason,
        target: ResolveTarget::Call(call_id),
        next,
    }
}

pub(super) fn of_unclaimed(
    reason: ResolveReason,
    call_id: CallId,
    attempt: u32,
    next: Next,
) -> Resolve {
    Resolve {
        reason,
        target: ResolveTarget::Unclaimed {
            call_id,
            attempt: number(attempt),
        },
        next,
    }
}

pub(super) fn lost(attempt: &AttemptRef, next: Next) -> Resolve {
    of_attempt(ResolveReason::AttemptLost, attempt, next)
}

pub(super) fn timed_out(attempt: &AttemptRef, next: Next) -> Resolve {
    of_attempt(ResolveReason::AttemptTimedOut, attempt, next)
}

pub(super) fn fail(code: OutcomeCode, detail_code: &str) -> ResolveReason {
    ResolveReason::Fail {
        outcome: decided(code, detail_code),
    }
}

pub(super) fn queue_expired(attempt: &AttemptRef, code: OutcomeCode, next: Next) -> Resolve {
    of_attempt(
        ResolveReason::QueueExpired {
            outcome: decided(code, ""),
        },
        attempt,
        next,
    )
}

pub(super) fn wait_expired(call_id: CallId, next: Next) -> Resolve {
    of_call(ResolveReason::WaitExpired, call_id, next)
}

pub(super) fn deadline_of(call_id: CallId) -> Resolve {
    of_call(ResolveReason::Deadline, call_id, Next::Final)
}

/// A move of a call of [`create`] admitted at [`conformance_start`]: what every scenario of this module and of
/// the ones that share its helpers admits.
pub(super) fn call_moved(
    left: CallState,
    entered: CallState,
    outcome: Option<Outcome>,
) -> CallMove {
    call_of_moved(create(), conformance_start(), left, entered, outcome)
}

/// [`call_moved`] for a call admitted at `admitted_at`, the time the shard that holds it stamped.
pub(super) fn call_moved_admitted_at(
    admitted_at: Ts,
    left: CallState,
    entered: CallState,
    outcome: Option<Outcome>,
) -> CallMove {
    call_of_moved(create(), admitted_at, left, entered, outcome)
}

/// `call` with what its transition led to.
pub(super) fn leading_to(call: CallMove, led_to: LedTo) -> CallMove {
    CallMove { led_to, ..call }
}

/// The retry of an attempt that ended with the outcome a failing party decided with `code`: the retry is
/// attempt `attempt` and due at `at`.
pub(super) fn retrying_after(code: OutcomeCode, attempt: u32, at: Ts) -> LedTo {
    LedTo::Retry {
        outcome: decided(code, ""),
        attempt: number(attempt),
        at,
    }
}

/// `moved` with what its transition led to.
pub(super) fn led_to_by(moved: Moved, led_to: LedTo) -> Moved {
    Moved {
        call: leading_to(moved.call, led_to),
        ..moved
    }
}

/// A move of a request-response call of `op` admitted at `admitted_at`.
pub(super) fn call_of_moved(
    op: OpId,
    admitted_at: Ts,
    left: CallState,
    entered: CallState,
    outcome: Option<Outcome>,
) -> CallMove {
    CallMove {
        sampled: false,
        trace_id: None,
        led_to: LedTo::Nothing,
        op,
        exchange_pattern: ExchangePattern::RequestResponse,
        admitted_at,
        left,
        entered,
        outcome,
    }
}

/// The group an attempt ran in: the group of its branch, or [`GROUP`] for a unicast call.
fn group_of(attempt: &AttemptRef) -> GroupName {
    match &attempt.branch {
        Branch::Group(name) => name.clone(),
        Branch::Unicast => group(GROUP),
    }
}

/// A move of an attempt of a call of [`create`].
pub(super) fn attempt_moved(
    attempt: &AttemptRef,
    left: AttemptPhase,
    entered: AttemptPhase,
    outcome: Option<Outcome>,
) -> AttemptMove {
    attempt_of_moved(create(), attempt, left, entered, outcome)
}

/// A move of an attempt of a call of `op`.
pub(super) fn attempt_of_moved(
    op: OpId,
    attempt: &AttemptRef,
    left: AttemptPhase,
    entered: AttemptPhase,
    outcome: Option<Outcome>,
) -> AttemptMove {
    AttemptMove {
        attempt: attempt.clone(),
        op,
        group: group_of(attempt),
        left,
        entered,
        outcome,
    }
}

pub(super) fn made_new(call: CallMove, attempts: Vec<AttemptMove>) -> Moved {
    Moved {
        made: Made::New,
        call,
        attempts,
    }
}

pub(super) fn made_again(
    state: CallState,
    outcome: Option<Outcome>,
    attempts: Vec<AttemptMove>,
) -> Moved {
    made_again_admitted_at(conformance_start(), state, outcome, attempts)
}

/// [`made_again`] for a call of [`create`] admitted at `admitted_at`, the time the shard that holds it stamped.
pub(super) fn made_again_admitted_at(
    admitted_at: Ts,
    state: CallState,
    outcome: Option<Outcome>,
    attempts: Vec<AttemptMove>,
) -> Moved {
    Moved {
        made: Made::Replay,
        call: call_of_moved(create(), admitted_at, state, state, outcome),
        attempts,
    }
}

pub(super) fn applied(call: CallMove, attempts: Vec<AttemptMove>) -> Transition {
    Transition::Applied(made_new(call, attempts))
}

pub(super) fn accepted(is_final: bool, moved: Moved) -> Completion {
    Completion::Accepted { is_final, moved }
}

pub(super) fn cancel_request() -> CancelRequest {
    CancelRequest {
        reason: "caller gave up".to_owned(),
        by: "client-a".to_owned(),
    }
}

pub(super) fn by_id(call_id: CallId) -> CallSelector {
    CallSelector::CallId(call_id)
}

pub(super) async fn branch_of<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: &CallId,
) -> Result<BranchRecord, ConformanceError> {
    record_of(backend, call_id)
        .await?
        .branches
        .into_iter()
        .next()
        .ok_or(ConformanceError::Setup {
            what: "the call has its one branch",
        })
}

pub(super) fn attempt_of(branch: &BranchRecord, attempt: u32) -> Option<&AttemptRecord> {
    branch
        .attempts
        .iter()
        .find(|record| record.attempt == number(attempt))
}

/// The state, current attempt, retries, redeliveries and outcomes a branch is in.
pub(super) fn standing(
    branch: &BranchRecord,
) -> (CallState, u32, u32, u32, Option<Outcome>, Option<Outcome>) {
    (
        branch.state,
        branch.current_attempt.get(),
        branch.retries,
        branch.redeliveries,
        branch.pending_outcome.clone(),
        branch.outcome.clone(),
    )
}

pub(super) fn retry_due_of(call_id: CallId) -> Vec<(ExpiryKind, ExpirySubject)> {
    vec![(
        ExpiryKind::RetryDue,
        ExpirySubject::Branch {
            call_id,
            branch: Branch::Unicast,
        },
    )]
}

pub(super) async fn claimed_of<B: Backend>(
    backend: &FaultyBackend<B>,
    kind: ExpiryKind,
) -> Result<Vec<(ExpiryKind, ExpirySubject)>, ConformanceError> {
    Ok(subjects(
        &backend
            .claim_expired(ClaimId::generate(), kind, 100, CLAIM_TTL)
            .await?,
    ))
}

/// A responder of `call`'s op in a Session of its own, registered now.
pub(super) async fn register_responder<B: Backend>(
    backend: &FaultyBackend<B>,
    session_name: &str,
    call: &NewCall,
) -> Result<Registration, ConformanceError> {
    let responder = registration(
        &session(session_name),
        NodeId::generate(),
        &group(GROUP),
        std::slice::from_ref(&call.op),
    );
    backend.register(responder.clone()).await?;
    Ok(responder)
}

/// What `responder` is given by a claim of one invocation whose attempt lease lasts `lease`.
pub(super) async fn claim_one<B: Backend>(
    backend: &FaultyBackend<B>,
    responder: &Registration,
    claim_id: &str,
    lease: Duration,
) -> Result<Option<Invocation>, ConformanceError> {
    let request = crate::types::ClaimRequest {
        lease_ttl: lease,
        ..claim_request(responder, claim_id, 1)
    };
    Ok(backend.claim_invocations(request).await?.invocations.pop())
}

/// Queues `call` and has a new responder claim it with an attempt lease of `lease`.
pub(super) async fn run_leased<B: Backend>(
    fixture: &ConformanceFixture<B>,
    call: NewCall,
    lease: Duration,
) -> Result<Running, ConformanceError> {
    let backend = fixture.backend();
    let responder = register_responder(backend, "responder-session", &call).await?;
    queue(backend, &call).await?;
    let invocation = claim_one(backend, &responder, "claim-of-the-first-attempt", lease)
        .await?
        .ok_or(ConformanceError::Setup {
            what: "the responder claims the queued call",
        })?;
    Ok(Running {
        call,
        responder,
        invocation,
    })
}

/// The call after its first attempt timed out and a retry was scheduled: the attempt stops and the call waits in
/// `BACKOFF`.
pub(super) struct TimedOut {
    pub(super) answer: Transition,
    pub(super) running: Running,
    pub(super) stopped_at: Ts,
    pub(super) retry_at: Ts,
}

/// `call` with a ten second attempt timeout, `stop_grace` and a deadline `call_timeout` after the start, whose
/// first attempt timed out and was told to retry `retry_after` later.
#[expect(
    clippy::expect_used,
    reason = "a sample call always has a policy snapshot"
)]
pub(super) async fn timed_out_for_retry<B: Backend>(
    fixture: &ConformanceFixture<B>,
    mut call: NewCall,
    stop_grace: Duration,
    call_timeout: Duration,
    retry_after: Duration,
) -> Result<TimedOut, ConformanceError> {
    let backend = fixture.backend();
    call.record
        .policy
        .as_mut()
        .expect("a sample call always has a policy snapshot")
        .attempt_timeout_ms = Some(10_000);
    call.record.stop_grace_ms = u64::try_from(stop_grace.as_millis()).unwrap_or(u64::MAX);
    call.timeout = call_timeout;
    let running = run(fixture, call).await?;
    let timed_out_at = later(running.call.admitted_at(), Duration::from_secs(10));
    let retry_at = later(timed_out_at, retry_after);
    fixture
        .clock()
        .set(running.call.test_time_at(timed_out_at))?;
    let answer = backend
        .resolve(timed_out(
            &running.attempt(),
            Next::StopAndRetryAt(retry_at),
        ))
        .await?;
    assert!(
        matches!(answer, Transition::Applied(_)),
        "the attempt timeout stops the attempt and schedules the retry: {answer:?}"
    );
    Ok(TimedOut {
        answer,
        running,
        stopped_at: timed_out_at,
        retry_at,
    })
}

impl TimedOut {
    pub(super) fn call_id(&self) -> CallId {
        self.running.call_id()
    }

    pub(super) fn first(&self) -> AttemptRef {
        self.running.attempt()
    }

    /// Sets the test clock to the time at which the shard that holds the call reads `shard_time`.
    pub(super) fn set_clock_to<B: Backend>(
        &self,
        fixture: &ConformanceFixture<B>,
        shard_time: Ts,
    ) -> Result<(), ConformanceError> {
        fixture
            .clock()
            .set(self.running.call.test_time_at(shard_time))?;
        Ok(())
    }

    pub(super) fn second(&self) -> AttemptRef {
        unicast_attempt(self.call_id(), 2)
    }

    /// Moves time to the retry, dispatches the second attempt, and has the call's responder claim it.
    pub(super) async fn second_attempt_claimed<B: Backend>(
        &self,
        fixture: &ConformanceFixture<B>,
    ) -> Result<Invocation, ConformanceError> {
        self.second_attempt_queued(fixture).await?;
        claim_one(
            fixture.backend(),
            &self.running.responder,
            "claim-of-the-second-attempt",
            ATTEMPT_LEASE_TTL,
        )
        .await?
        .ok_or(ConformanceError::Setup {
            what: "the responder claims the second attempt",
        })
    }

    /// Moves time to the retry and dispatches the second attempt.
    pub(super) async fn second_attempt_queued<B: Backend>(
        &self,
        fixture: &ConformanceFixture<B>,
    ) -> Result<(), ConformanceError> {
        self.set_clock_to(fixture, self.retry_at)?;
        let dispatched = fixture
            .backend()
            .dispatch(
                &self.call_id(),
                dispatch_attempt(2, self.running.call.deadline()),
            )
            .await?;
        assert!(
            matches!(dispatched, Transition::Applied(_)),
            "the retry dispatches the second attempt: {dispatched:?}"
        );
        Ok(())
    }
}

pub async fn f37_a_retry_ends_the_attempt_and_the_call_waits_in_backoff_until_one_reaper_dispatches_the_next<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    let call_id = running.call_id();
    let retry_at = later(conformance_start(), BACKOFF);
    let ended = with_declared_error(attempt_outcome(OutcomeCode::AppError, Executed::No), true);

    assert_eq!(
        backend
            .complete(
                &running.attempt(),
                super::scenarios::app_error(true),
                Next::RetryAt(retry_at)
            )
            .await?,
        accepted(
            false,
            made_new(
                leading_to(
                    call_moved(CallState::Running, CallState::Backoff, None),
                    LedTo::Retry {
                        outcome: ended.clone(),
                        attempt: number(2),
                        at: retry_at
                    }
                ),
                vec![attempt_moved(
                    &running.attempt(),
                    AttemptPhase::Running,
                    AttemptPhase::Ended,
                    Some(ended.clone())
                )]
            )
        ),
        "a retryable error with a retry ends its attempt and sends the call to BACKOFF without finishing it"
    );
    let branch = branch_of(backend, &call_id).await?;
    assert_eq!(
        standing(&branch),
        (CallState::Backoff, 2, 1, 0, None, None),
        "the current attempt advanced to the retry and one retry was counted, no redelivery"
    );
    assert_eq!(
        attempt_of(&branch, 1).map(|attempt| (attempt.outcome.clone(), attempt.ended_at)),
        Some((Some(ended), Some(conformance_start()))),
        "the first attempt ended with its own outcome"
    );
    assert_eq!(
        record_of(backend, &call_id).await?.state,
        CallState::Backoff,
        "the call is in BACKOFF"
    );

    f37_dispatch_at_the_retry_time(&fixture, &running, retry_at).await
}

/// The second half of a retry: a reaper claims the `RetryDue` entry, dispatches the next attempt once and the
/// responder completes it.
async fn f37_dispatch_at_the_retry_time<B: Backend>(
    fixture: &ConformanceFixture<B>,
    running: &Running,
    retry_at: Ts,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let call_id = running.call_id();
    fixture.clock().set(earlier(retry_at, ONE_MICROSECOND))?;
    assert_eq!(
        claimed_of(backend, ExpiryKind::RetryDue).await?,
        Vec::new(),
        "the RetryDue entry is not due before the retry time"
    );
    fixture.clock().set(retry_at)?;
    let (first_reaper, second_reaper) = tokio::join!(
        backend.claim_expired(ClaimId::generate(), ExpiryKind::RetryDue, 10, CLAIM_TTL),
        backend.claim_expired(ClaimId::generate(), ExpiryKind::RetryDue, 10, CLAIM_TTL)
    );
    let claimed = [first_reaper?, second_reaper?].concat();
    assert_eq!(
        subjects(&claimed),
        retry_due_of(call_id),
        "of two racing reapers exactly one gets the RetryDue entry of the call's branch"
    );

    assert_eq!(
        backend
            .dispatch(&call_id, dispatch_attempt(3, running.call.deadline()))
            .await?,
        Transition::Stale,
        "a dispatch from BACKOFF must name the branch's current attempt: the call has moved on from attempt 3"
    );
    assert_eq!(
        branch_of(backend, &call_id).await?.state,
        CallState::Backoff,
        "a refused dispatch changes nothing"
    );
    let dispatch = dispatch_attempt(2, running.call.deadline());
    assert_eq!(
        backend.dispatch(&call_id, dispatch.clone()).await?,
        applied(
            call_moved(CallState::Backoff, CallState::Queued, None),
            Vec::new()
        ),
        "the reaper dispatches attempt 2 from BACKOFF"
    );
    assert_eq!(
        backend.dispatch(&call_id, dispatch).await?,
        Transition::Stale,
        "the dispatch sent again, as by another reaper, finds the call queued"
    );
    assert_eq!(
        entries_due_for(fixture, call_id, retry_at).await?,
        Vec::new(),
        "dispatching removed the RetryDue entry"
    );

    let second = claim_one(backend, &running.responder, "second", ATTEMPT_LEASE_TTL)
        .await?
        .ok_or(ConformanceError::Setup {
            what: "the responder claims the retry",
        })?;
    assert_eq!(
        second.attempt_ref,
        unicast_attempt(call_id, 2),
        "the invocation is of attempt 2"
    );
    backend
        .complete(&second.attempt_ref, ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        record_of(backend, &call_id).await?.outcome,
        Some(call_outcome(call_id, OutcomeCode::Ok, Executed::Yes, 2)),
        "the retried call completes with two attempts made"
    );
    Ok(())
}

/// Checks what every pre-claim retry shares: the call waits in `BACKOFF` with only its `RetryDue` entry, and the
/// second attempt dispatched at the retry time is claimed and completes the call.
async fn assert_backoff_then_second_attempt<B: Backend>(
    fixture: &ConformanceFixture<B>,
    call: &NewCall,
    responder: &Registration,
    retry_at: Ts,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let call_id = call.call_id;
    assert_eq!(
        standing(&branch_of(backend, &call_id).await?),
        (CallState::Backoff, 2, 1, 0, None, None),
        "the call waits in BACKOFF with the next attempt current and one retry counted"
    );
    assert_eq!(
        claim_one(backend, responder, "nothing-to-claim", ATTEMPT_LEASE_TTL).await?,
        None,
        "no invocation is queued while the call backs off"
    );
    assert_eq!(
        entries_due_for(fixture, call_id, retry_at).await?,
        retry_due_of(call_id),
        "only the RetryDue entry is left: the Dispatch, Wait and Queue entries went with the attempt"
    );
    assert!(matches!(
        backend
            .dispatch(&call_id, dispatch_attempt(2, call.deadline()))
            .await?,
        Transition::Applied(_)
    ));
    let second = claim_one(backend, responder, "second", ATTEMPT_LEASE_TTL)
        .await?
        .ok_or(ConformanceError::Setup {
            what: "the responder claims the retry",
        })?;
    assert_eq!(second.attempt_ref, unicast_attempt(call_id, 2));
    backend
        .complete(&second.attempt_ref, ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        record_of(backend, &call_id).await?.outcome,
        Some(call_outcome(call_id, OutcomeCode::Ok, Executed::Yes, 2))
    );
    Ok(())
}

pub async fn f84_a_pre_claim_no_responders_or_overloaded_with_a_retry_goes_to_backoff<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let retry_at = later(conformance_start(), Duration::from_secs(7));
    let expiry = later(conformance_start(), Duration::from_secs(5));
    for code in [OutcomeCode::NoResponders, OutcomeCode::Overloaded] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let call = new_call(&create(), conformance_start());
        let responder = register_responder(backend, "responder-session", &call).await?;
        backend.admit(call.clone()).await?;
        backend
            .dispatch(&call.call_id, dispatch_to(&group(GROUP), expiry))
            .await?;
        fixture.clock().set(expiry)?;
        assert_eq!(
            backend
                .resolve(queue_expired(
                    &unicast_attempt(call.call_id, 1),
                    code,
                    Next::RetryAt(retry_at)
                ))
                .await?,
            applied(
                leading_to(
                    call_moved(CallState::Queued, CallState::Backoff, None),
                    retrying_after(code, 2, retry_at)
                ),
                Vec::new()
            ),
            "a queue expiry with {code:?} and a retry sends the queued call to BACKOFF"
        );
        assert_eq!(
            backend
                .resolve(queue_expired(
                    &unicast_attempt(call.call_id, 1),
                    code,
                    Next::RetryAt(retry_at)
                ))
                .await?,
            Transition::Stale,
            "the expiry sent again finds the call in BACKOFF"
        );
        assert_backoff_then_second_attempt(&fixture, &call, &responder, retry_at).await?;
    }

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    let responder = register_responder(backend, "responder-session", &call).await?;
    backend.admit(call.clone()).await?;
    backend.wait_one(&call.call_id, expiry, None).await?;
    fixture.clock().set(expiry)?;
    assert_eq!(
        backend
            .resolve(wait_expired(call.call_id, Next::RetryAt(retry_at)))
            .await?,
        applied(
            leading_to(
                call_moved(CallState::Waiting, CallState::Backoff, None),
                retrying_after(OutcomeCode::NoResponders, 2, retry_at)
            ),
            Vec::new()
        ),
        "a wait expiry with a retry sends the waiting call to BACKOFF"
    );
    assert_backoff_then_second_attempt(&fixture, &call, &responder, retry_at).await?;

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    let responder = register_responder(backend, "responder-session", &call).await?;
    backend.admit(call.clone()).await?;
    assert_eq!(
        backend
            .resolve(of_unclaimed(
                fail(OutcomeCode::NoResponders, ""),
                call.call_id,
                1,
                Next::RetryAt(retry_at)
            ))
            .await?,
        applied(
            leading_to(
                call_moved(CallState::Admitted, CallState::Backoff, None),
                retrying_after(OutcomeCode::NoResponders, 2, retry_at)
            ),
            Vec::new()
        ),
        "a pre-claim failure of an admitted call with a retry sends it to BACKOFF"
    );
    assert_backoff_then_second_attempt(&fixture, &call, &responder, retry_at).await
}

pub async fn f85_a_retry_due_with_no_usable_group_retries_again_or_ends_the_call<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    let call_id = running.call_id();
    let first_retry = later(conformance_start(), BACKOFF);
    backend
        .complete(
            &running.attempt(),
            super::scenarios::app_error(true),
            Next::RetryAt(first_retry),
        )
        .await?;
    fixture.clock().set(first_retry)?;
    assert_eq!(
        claimed_of(backend, ExpiryKind::RetryDue).await?,
        retry_due_of(call_id)
    );

    let second_retry = later(first_retry, BACKOFF);
    assert_eq!(
        backend
            .resolve(of_unclaimed(
                fail(OutcomeCode::NoResponders, ""),
                call_id,
                2,
                Next::RetryAt(second_retry)
            ))
            .await?,
        applied(
            leading_to(
                call_moved(CallState::Backoff, CallState::Backoff, None),
                retrying_after(OutcomeCode::NoResponders, 3, second_retry)
            ),
            Vec::new()
        ),
        "attempt 2 found no usable group and is retried: the call stays in BACKOFF"
    );
    assert_eq!(
        standing(&branch_of(backend, &call_id).await?),
        (CallState::Backoff, 3, 2, 0, None, None),
        "the current attempt moved on to 3 and two retries were counted"
    );
    fixture
        .clock()
        .set(earlier(second_retry, ONE_MICROSECOND))?;
    assert_eq!(
        claimed_of(backend, ExpiryKind::RetryDue).await?,
        Vec::new(),
        "the RetryDue entry moved to the new retry time, though a reaper held it"
    );
    fixture.clock().set(second_retry)?;
    assert_eq!(
        claimed_of(backend, ExpiryKind::RetryDue).await?,
        retry_due_of(call_id)
    );

    assert_eq!(
        backend
            .resolve(of_unclaimed(
                fail(OutcomeCode::Overloaded, ""),
                call_id,
                3,
                Next::Final
            ))
            .await?,
        applied(
            call_moved(
                CallState::Backoff,
                CallState::Completed,
                Some(call_outcome(
                    call_id,
                    OutcomeCode::Overloaded,
                    Executed::No,
                    1
                ))
            ),
            Vec::new()
        ),
        "attempt 3 found no usable group and no retry follows: the call ends with the core's outcome"
    );
    assert_eq!(
        entries_due_for(&fixture, call_id, running.call.deadline()).await?,
        Vec::new(),
        "a completed call keeps no RetryDue entry"
    );
    assert_eq!(
        backend
            .resolve(of_unclaimed(
                fail(OutcomeCode::Overloaded, ""),
                call_id,
                3,
                Next::Final
            ))
            .await?,
        Transition::Stale,
        "the completed call is past any retry"
    );
    Ok(())
}

pub async fn f38_a_redelivery_returns_the_call_to_the_queue_of_its_group_as_the_next_attempt<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    let running = run_leased(&fixture, call, SHORT_LEASE).await?;
    let call_id = running.call_id();
    let lease_ends = later(conformance_start(), SHORT_LEASE);
    fixture.clock().set(lease_ends)?;
    let mut queue_events = backend
        .subscribe(&[Channel::Queue {
            op: create(),
            group: QueueGroup::Group(group(GROUP)),
        }])
        .await?;
    let redeliver = redelivery_until(running.call.deadline());

    assert_eq!(
        backend
            .resolve(lost(&running.attempt(), redeliver.clone()))
            .await?,
        applied(
            leading_to(
                call_moved(CallState::Running, CallState::Queued, None),
                LedTo::Redelivery {
                    group: group(GROUP)
                }
            ),
            vec![attempt_moved(
                &running.attempt(),
                AttemptPhase::Running,
                AttemptPhase::Ended,
                Some(attempt_outcome(
                    OutcomeCode::ResponderLost,
                    Executed::Unknown
                ))
            )]
        ),
        "a lost lease with a redelivery ends the attempt and queues the call again"
    );
    assert_eq!(
        standing(&branch_of(backend, &call_id).await?),
        (CallState::Queued, 2, 0, 1, None, None),
        "attempt 2 is current, one redelivery and no retry was counted"
    );
    assert_eq!(
        next_event(&mut queue_events).await?,
        Event::Enqueued {
            op: create(),
            group: QueueGroup::Group(group(GROUP)),
        },
        "the queue of the same group learns of the invocation"
    );
    assert_eq!(
        backend.resolve(lost(&running.attempt(), redeliver)).await?,
        Transition::Stale,
        "the lost lease sent again finds the attempt ended"
    );

    let replacement = register_responder(backend, "replacement-session", &running.call).await?;
    let again = claim_one(backend, &replacement, "replacement", ATTEMPT_LEASE_TTL)
        .await?
        .ok_or(ConformanceError::Setup {
            what: "the replacement claims the redelivery",
        })?;
    assert_eq!(
        again.attempt_ref,
        unicast_attempt(call_id, 2),
        "the redelivered invocation is of attempt 2"
    );
    backend
        .complete(&again.attempt_ref, ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        record_of(backend, &call_id).await?.outcome,
        Some(call_outcome(call_id, OutcomeCode::Ok, Executed::Yes, 2)),
        "a redelivery counts in the attempts of the outcome"
    );
    Ok(())
}

pub async fn f90_a_redelivered_invocation_stays_claimable_until_the_deadline<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run_leased(
        &fixture,
        new_call(&create(), conformance_start()),
        SHORT_LEASE,
    )
    .await?;
    let deadline = running.call.deadline();
    fixture
        .clock()
        .set(later(conformance_start(), SHORT_LEASE))?;
    backend
        .resolve(lost(&running.attempt(), redelivery_until(deadline)))
        .await?;

    fixture.clock().set(earlier(deadline, ONE_MICROSECOND))?;
    assert_eq!(
        claimed_of(backend, ExpiryKind::Queue).await?,
        Vec::new(),
        "the queue expiry of the redelivery is not due before the deadline"
    );
    let replacement = register_responder(backend, "replacement-session", &running.call).await?;
    let claimed = claim_one(backend, &replacement, "late", ATTEMPT_LEASE_TTL).await?;
    assert_eq!(
        claimed.map(|invocation| invocation.attempt_ref),
        Some(unicast_attempt(running.call_id(), 2)),
        "a responder that appears just before the deadline claims the redelivery"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run_leased(
        &fixture,
        new_call(&create(), conformance_start()),
        SHORT_LEASE,
    )
    .await?;
    fixture
        .clock()
        .set(later(conformance_start(), SHORT_LEASE))?;
    backend
        .resolve(lost(
            &running.attempt(),
            redelivery_until(running.call.deadline()),
        ))
        .await?;
    fixture.clock().set(running.call.deadline())?;
    let replacement = register_responder(backend, "replacement-session", &running.call).await?;
    assert_eq!(
        claim_one(backend, &replacement, "too-late", ATTEMPT_LEASE_TTL).await?,
        None,
        "at the deadline the redelivery is no longer claimable"
    );
    assert_eq!(
        backend.resolve(deadline_of(running.call_id())).await?,
        applied(
            call_moved(
                CallState::Queued,
                CallState::Completed,
                Some(call_outcome(
                    running.call_id(),
                    OutcomeCode::DeadlineExceeded,
                    Executed::Unknown,
                    2
                ))
            ),
            Vec::new()
        ),
        "the deadline completes the call and deletes its queued redelivery"
    );
    Ok(())
}

pub async fn f104_redeliveries_do_not_consume_max_attempts<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    let call_id = call.call_id;
    let deadline = call.deadline();
    let running = run_leased(&fixture, call, SHORT_LEASE).await?;
    let responder = running.responder.clone();

    backend
        .complete(
            &running.attempt(),
            super::scenarios::app_error(true),
            Next::RetryAt(later(conformance_start(), BACKOFF)),
        )
        .await?;
    fixture.clock().set(later(conformance_start(), BACKOFF))?;
    backend
        .dispatch(&call_id, dispatch_attempt(2, deadline))
        .await?;
    let second = claim_one(backend, &responder, "second", SHORT_LEASE).await?;
    assert_eq!(
        second.map(|invocation| invocation.attempt_ref),
        Some(unicast_attempt(call_id, 2))
    );

    let redeliver = redelivery_until(deadline);
    let mut lease_ends = later(conformance_start(), BACKOFF + SHORT_LEASE);
    for (attempt, redeliveries) in [(2, 1), (3, 2)] {
        fixture.clock().set(lease_ends)?;
        assert!(matches!(
            backend
                .resolve(lost(&unicast_attempt(call_id, attempt), redeliver.clone()))
                .await?,
            Transition::Applied(_)
        ));
        assert_eq!(
            standing(&branch_of(backend, &call_id).await?),
            (CallState::Queued, attempt + 1, 1, redeliveries, None, None),
            "after redelivery {redeliveries} the one retry is still the only one counted"
        );
        let claimed = claim_one(
            backend,
            &responder,
            &format!("again-{attempt}"),
            SHORT_LEASE,
        )
        .await?;
        assert_eq!(
            claimed.map(|invocation| invocation.attempt_ref),
            Some(unicast_attempt(call_id, attempt + 1))
        );
        lease_ends = later(lease_ends, SHORT_LEASE);
    }
    backend
        .complete(&unicast_attempt(call_id, 4), ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        record_of(backend, &call_id).await?.outcome,
        Some(call_outcome(call_id, OutcomeCode::Ok, Executed::Yes, 4)),
        "the outcome counts the retry and both redeliveries as attempts"
    );
    Ok(())
}

pub async fn f75_a_queued_invocation_is_deleted_when_its_call_becomes_terminal<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let timed_out = timed_out_for_retry(
        &fixture,
        plain_call(backend).await?,
        Duration::ZERO,
        Duration::from_secs(60),
        BACKOFF,
    )
    .await?;
    timed_out.second_attempt_queued(&fixture).await?;
    let queued = record_of(backend, &timed_out.call_id()).await?;
    assert_eq!(queued.state, CallState::Queued, "attempt 2 is queued");
    assert!(
        matches!(
            backend
                .complete(&timed_out.first(), ok_result("late"), Next::Final)
                .await?,
            Completion::Accepted { is_final: true, .. }
        ),
        "the stopping first attempt wins late while the retry is queued"
    );
    let record = record_of(backend, &timed_out.call_id()).await?;
    assert_eq!(
        record.outcome,
        Some(call_outcome(
            timed_out.call_id(),
            OutcomeCode::Ok,
            Executed::Yes,
            2
        ))
    );
    assert_eq!(
        claim_one(
            backend,
            &timed_out.running.responder,
            "after",
            ATTEMPT_LEASE_TTL
        )
        .await?,
        None,
        "the queued retry was deleted with the win"
    );
    assert_eq!(
        entries_due_for(
            &fixture,
            timed_out.call_id(),
            timed_out.running.call.deadline()
        )
        .await?,
        Vec::new(),
        "and so was its Queue entry, with every other entry of the call"
    );

    for (what, ends_the_call) in [("a cancel", true), ("the deadline", false)] {
        f75_after_a_redelivery(factory, what, ends_the_call).await?;
    }
    super::broadcast::f75_for_a_branch(factory).await?;
    Ok(())
}

async fn f75_after_a_redelivery<F: BackendFactory>(
    factory: &F,
    what: &str,
    ends_the_call: bool,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run_leased(
        &fixture,
        new_call(&create(), conformance_start()),
        SHORT_LEASE,
    )
    .await?;
    let call_id = running.call_id();
    fixture
        .clock()
        .set(later(conformance_start(), SHORT_LEASE))?;
    backend
        .resolve(lost(
            &running.attempt(),
            redelivery_until(running.call.deadline()),
        ))
        .await?;
    let finished = if ends_the_call {
        let CancelResult::Finished { outcome, .. } =
            backend.cancel(by_id(call_id), cancel_request()).await?
        else {
            return Err(ConformanceError::Setup {
                what: "a cancel finishes a call with no live attempt",
            });
        };
        outcome
    } else {
        fixture.clock().set(running.call.deadline())?;
        let Transition::Applied(moved) = backend.resolve(deadline_of(call_id)).await? else {
            return Err(ConformanceError::Setup {
                what: "the deadline applies to a queued call",
            });
        };
        moved.call.outcome.ok_or(ConformanceError::Setup {
            what: "the deadline completes the queued call",
        })?
    };
    assert_eq!(
        finished.attempts, 2,
        "{what}: the queued redelivery counts as an attempt made"
    );
    let replacement = register_responder(backend, "replacement-session", &running.call).await?;
    assert_eq!(
        claim_one(backend, &replacement, "none", ATTEMPT_LEASE_TTL).await?,
        None,
        "{what} deleted the queued redelivery"
    );
    assert_eq!(
        entries_due_for(&fixture, call_id, running.call.deadline()).await?,
        Vec::new(),
        "{what} removed the Queue entry of the redelivery"
    );
    Ok(())
}

pub async fn f29_a_claim_by_the_avoided_session_skips_the_invocation_for_one_second<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    let avoided = register_responder(backend, "avoided-session", &call).await?;
    backend.admit(call.clone()).await?;
    backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                avoid_session: Some(session("avoided-session")),
                ..dispatch_to(&group(GROUP), call.deadline())
            },
        )
        .await?;

    assert_eq!(
        claim_one(backend, &avoided, "at-once", ATTEMPT_LEASE_TTL).await?,
        None,
        "the avoided Session is skipped while the invocation is new"
    );
    let second = Duration::from_secs(1);
    fixture
        .clock()
        .set(earlier(later(conformance_start(), second), ONE_MICROSECOND))?;
    assert_eq!(
        claim_one(backend, &avoided, "just-before", ATTEMPT_LEASE_TTL).await?,
        None,
        "and still one microsecond before it is a second old"
    );
    let other = register_responder(backend, "other-session", &call).await?;
    let given = claim_one(backend, &other, "other", ATTEMPT_LEASE_TTL).await?;
    assert_eq!(
        given.map(|invocation| invocation.attempt_ref),
        Some(unicast_attempt(call.call_id, 1)),
        "another Session claims it at once, though the avoided one could not"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    let avoided = register_responder(backend, "avoided-session", &call).await?;
    backend.admit(call.clone()).await?;
    backend
        .dispatch(
            &call.call_id,
            DispatchSpec {
                avoid_session: Some(session("avoided-session")),
                ..dispatch_to(&group(GROUP), call.deadline())
            },
        )
        .await?;
    fixture.clock().set(later(conformance_start(), second))?;
    let given = claim_one(backend, &avoided, "after-a-second", ATTEMPT_LEASE_TTL).await?;
    assert_eq!(
        given.map(|invocation| invocation.attempt_ref),
        Some(unicast_attempt(call.call_id, 1)),
        "the avoided Session is allowed the invocation once it is a second old: it never starves"
    );
    Ok(())
}

pub async fn f210_an_acknowledgement_leaves_a_retry_entry_a_later_backoff_created_after_its_claim<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    let call_id = running.call_id();
    let first_retry = later(conformance_start(), BACKOFF);
    let second_retry = later(first_retry, BACKOFF);

    backend
        .complete(
            &running.attempt(),
            super::scenarios::app_error(true),
            Next::RetryAt(first_retry),
        )
        .await?;
    fixture.clock().set(first_retry)?;
    let claim = ClaimId::generate();
    let claimed = backend
        .claim_expired(claim.clone(), ExpiryKind::RetryDue, 10, CLAIM_TTL)
        .await?;
    assert_eq!(claimed.len(), 1, "the first retry is due and claimed");

    assert!(matches!(
        backend
            .dispatch(&call_id, dispatch_attempt(2, running.call.deadline()))
            .await?,
        Transition::Applied(_)
    ));
    claim_one(
        backend,
        &running.responder,
        "claim-of-the-second-attempt",
        ATTEMPT_LEASE_TTL,
    )
    .await?
    .ok_or(ConformanceError::Setup {
        what: "the responder claims the second attempt",
    })?;
    assert!(matches!(
        backend
            .resolve(of_attempt(
                fail(OutcomeCode::ResponderFailed, ""),
                &unicast_attempt(call_id, 2),
                Next::RetryAt(second_retry),
            ))
            .await?,
        Transition::Applied(_)
    ));

    backend
        .ack_expired(
            ExpiryKind::RetryDue,
            &claim,
            &claimed
                .iter()
                .map(|entry| entry.id().clone())
                .collect::<Vec<_>>(),
        )
        .await?;

    assert_eq!(
        entries_due_for(&fixture, call_id, second_retry).await?,
        vec![(
            ExpiryKind::RetryDue,
            ExpirySubject::Branch {
                call_id,
                branch: Branch::Unicast,
            }
        )],
        "the acknowledgement did not remove the entry the second backoff created: it is due at the second retry"
    );
    Ok(())
}

pub async fn f211_a_dispatch_from_backoff_is_stale_until_the_retry_is_due<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for broadcast in [false, true] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let call = if broadcast {
            super::broadcast::broadcast_call(conformance_start())
        } else {
            new_call(&create(), conformance_start())
        };
        backend.admit(call.clone()).await?;
        let retry_at = later(conformance_start(), BACKOFF);
        assert!(matches!(
            backend
                .resolve(of_unclaimed(
                    fail(OutcomeCode::NoResponders, ""),
                    call.call_id,
                    1,
                    Next::RetryAt(retry_at)
                ))
                .await?,
            Transition::Applied(_)
        ));
        let spec = || DispatchSpec {
            attempt: number(2),
            ..if broadcast {
                super::broadcast::broadcast_to(
                    &["eu", "us"],
                    Some(crate::types::CollectRule::All),
                    call.deadline(),
                )
            } else {
                dispatch_to(&group(GROUP), call.deadline())
            }
        };

        fixture.clock().set(earlier(retry_at, ONE_MICROSECOND))?;
        let before = record_of(backend, &call.call_id).await?;
        assert_eq!(
            backend.dispatch(&call.call_id, spec()).await?,
            Transition::Stale,
            "a dispatch a microsecond before the retry is due is stale (Broadcast: {broadcast})"
        );
        assert_eq!(record_of(backend, &call.call_id).await?, before);

        fixture.clock().set(retry_at)?;
        assert!(
            matches!(
                backend.dispatch(&call.call_id, spec()).await?,
                Transition::Applied(_)
            ),
            "a dispatch at the retry time applies (Broadcast: {broadcast})"
        );
    }
    Ok(())
}

pub async fn f212_a_dispatch_at_or_after_the_deadline_is_stale<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for broadcast in [false, true] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let call = if broadcast {
            super::broadcast::broadcast_call(conformance_start())
        } else {
            new_call(&create(), conformance_start())
        };
        backend.admit(call.clone()).await?;
        let queue_until = later(call.deadline(), Duration::from_secs(3600));
        let spec = || {
            if broadcast {
                super::broadcast::broadcast_to(
                    &["eu", "us"],
                    Some(crate::types::CollectRule::All),
                    queue_until,
                )
            } else {
                dispatch_to(&group(GROUP), queue_until)
            }
        };
        let before = record_of(backend, &call.call_id).await?;
        for at in [call.deadline(), later(call.deadline(), ONE_MICROSECOND)] {
            fixture.clock().set(at)?;
            assert_eq!(
                backend.dispatch(&call.call_id, spec()).await?,
                Transition::Stale,
                "an admitted call is not dispatched at or past its deadline (Broadcast: {broadcast})"
            );
            assert_eq!(record_of(backend, &call.call_id).await?, before);
        }
    }

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    backend.admit(call.clone()).await?;
    fixture
        .clock()
        .set(earlier(call.deadline(), ONE_MICROSECOND))?;
    assert!(
        matches!(
            backend
                .dispatch(
                    &call.call_id,
                    dispatch_to(
                        &group(GROUP),
                        later(call.deadline(), Duration::from_secs(3600))
                    )
                )
                .await?,
            Transition::Applied(_)
        ),
        "a microsecond before the deadline the call is dispatched"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    backend.admit(call.clone()).await?;
    let retry_at = later(conformance_start(), BACKOFF);
    backend
        .resolve(of_unclaimed(
            fail(OutcomeCode::NoResponders, ""),
            call.call_id,
            1,
            Next::RetryAt(retry_at),
        ))
        .await?;
    fixture.clock().set(call.deadline())?;
    assert_eq!(
        backend
            .dispatch(
                &call.call_id,
                DispatchSpec {
                    attempt: number(2),
                    ..dispatch_to(
                        &group(GROUP),
                        later(call.deadline(), Duration::from_secs(3600))
                    )
                }
            )
            .await?,
        Transition::Stale,
        "a retry whose time is long due is not dispatched at the deadline"
    );
    Ok(())
}
