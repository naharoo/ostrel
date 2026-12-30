use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{CallId, OpId};
use ostrel_gateway_proto::ostrel::Delivery;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, Outcome, OutcomeCode};
use ostrel_values::{NodeId, Ts};

use super::dedup::{attached, concurrently, idempotent, in_flight, record};
use super::events::await_event;
use super::quotas::{admit_under, slots, throttled};
use super::retrying::{call_of_moved, of_unclaimed};
use super::samples::{
    CALL_TIMEOUT, claim_request, dispatch_to, earlier, group, later, new_call, op, registration,
    session, subjects, unicast_attempt,
};
use super::scenarios::{
    CLAIM_TTL, GROUP, call_outcome, decided, entries_due_for, long_after_deadline, queue, record_of,
};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::types::{
    CallRecord, CallSelector, CallState, CancelRequest, CancelResult, Channel, ClaimId, Claimed,
    Event, ExpiryKind, ExpirySubject, Made, Moved, NewCall, Next, QueueGroup, Registration,
    Resolve, ResolveReason, ResolveTarget, Transition, WaitAnswer,
};
use crate::{Backend, BackendError};

const WAIT: Duration = Duration::from_secs(20);
const RECHECK: Duration = Duration::from_secs(8);
const ONE_MICROSECOND: Duration = Duration::from_micros(1);
const REASON: &str = "caller gave up";

pub(super) fn create() -> OpId {
    op("acme.orders.v1.Orders/Create")
}

/// When a call admitted at the start of a test stops waiting for a responder: well before its deadline.
pub(super) fn until(call: &NewCall) -> Ts {
    earlier(call.deadline(), CALL_TIMEOUT.saturating_sub(WAIT))
}

pub(super) fn new_move(call: &NewCall, left: CallState, entered: CallState) -> Transition {
    moved(call, Made::New, left, entered, None)
}

pub(super) fn replay_move(call: &NewCall, left: CallState, entered: CallState) -> Transition {
    moved(call, Made::Replay, left, entered, None)
}

/// The time `call` was admitted at: the time the test set before it admitted the call, which its deadline is
/// [`CALL_TIMEOUT`] after.
fn admitted_at(call: &NewCall) -> Ts {
    call.admitted_at()
}

/// What a transition of `call` that made no attempt move says, the call having been admitted at the time the
/// test set before admitting it.
fn moved(
    call: &NewCall,
    made: Made,
    left: CallState,
    entered: CallState,
    outcome: Option<Outcome>,
) -> Transition {
    Transition::Applied(Moved {
        made,
        call: call_of_moved(create(), admitted_at(call), left, entered, outcome),
        attempts: Vec::new(),
    })
}

fn wait_expired(call_id: CallId) -> Resolve {
    Resolve {
        reason: ResolveReason::WaitExpired,
        target: ResolveTarget::Call(call_id),
        next: Next::Final,
    }
}

fn deadline_of(call_id: CallId) -> Resolve {
    Resolve {
        reason: ResolveReason::Deadline,
        target: ResolveTarget::Call(call_id),
        next: Next::Final,
    }
}

fn branch_state(record: &CallRecord) -> Option<CallState> {
    record.branches.first().map(|branch| branch.state)
}

fn attempts_made(record: &CallRecord) -> Option<usize> {
    record.branches.first().map(|branch| branch.attempts.len())
}

fn no_responders(call_id: CallId) -> Outcome {
    call_outcome(call_id, OutcomeCode::NoResponders, Executed::No, 0)
}

pub(super) async fn admitted_call<B: Backend>(
    backend: &FaultyBackend<B>,
) -> Result<NewCall, ConformanceError> {
    let call = new_call(&create(), backend.now().await?);
    backend.admit(call.clone()).await?;
    Ok(call)
}

/// A call admitted now that waits for a responder until [`until`].
pub(super) async fn waiting_call<B: Backend>(
    backend: &FaultyBackend<B>,
) -> Result<NewCall, ConformanceError> {
    let call = admitted_call(backend).await?;
    assert_eq!(
        backend.wait_one(&call.call_id, until(&call), None).await?,
        new_move(&call, CallState::Admitted, CallState::Waiting),
        "an admitted call starts to wait"
    );
    Ok(call)
}

fn responder_in(call: &NewCall, name: &str, group_name: &str) -> Registration {
    registration(
        &session(name),
        NodeId::generate(),
        &group(group_name),
        std::slice::from_ref(&call.op),
    )
}

/// The `Wait` entries due now, claimed.
pub(super) async fn claimed_waits<B: Backend>(
    backend: &FaultyBackend<B>,
) -> Result<Vec<(ExpiryKind, ExpirySubject)>, ConformanceError> {
    Ok(subjects(
        &backend
            .claim_expired(ClaimId::generate(), ExpiryKind::Wait, 10, CLAIM_TTL)
            .await?,
    ))
}

pub(super) fn wait_of(call: &NewCall) -> Vec<(ExpiryKind, ExpirySubject)> {
    vec![(ExpiryKind::Wait, ExpirySubject::Call(call.call_id))]
}

/// The answer of a `wait` entry that made the move `transition` names.
pub(super) fn applied_wait(transition: Transition) -> Option<WaitAnswer> {
    match transition {
        Transition::Applied(moved) => Some(WaitAnswer::Applied(moved)),
        Transition::Stale => None,
    }
}

pub(super) fn cancel_request() -> CancelRequest {
    CancelRequest {
        reason: REASON.to_owned(),
        by: "client-a".to_owned(),
    }
}

/// Asserts that nothing is left of `call` that could still fire: no expiry entry of any kind.
async fn assert_no_entry_left<B: Backend>(
    fixture: &ConformanceFixture<B>,
    call: &NewCall,
    what: &str,
) -> Result<(), ConformanceError> {
    assert_eq!(
        entries_due_for(fixture, call.call_id, long_after_deadline(call)).await?,
        Vec::new(),
        "{what}: the call has no expiry entry left, whenever it is looked at"
    );
    Ok(())
}

pub async fn f150_wait_moves_an_admitted_call_to_waiting_and_reschedules_a_waiting_one<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_call(backend).await?;
    let wait_until = until(&call);

    assert!(
        matches!(
            backend
                .wait_one(
                    &call.call_id,
                    wait_until,
                    Some(later(wait_until, ONE_MICROSECOND))
                )
                .await,
            Err(BackendError::Invalid { .. })
        ),
        "a re-check after the end of the wait is invalid"
    );
    assert!(
        matches!(
            backend
                .wait_one(&call.call_id, later(call.deadline(), ONE_MICROSECOND), None)
                .await,
            Err(BackendError::Invalid { .. })
        ),
        "a wait that outlasts the call's deadline is invalid"
    );
    let untouched = record_of(backend, &call.call_id).await?;
    assert_eq!(
        (untouched.state, untouched.wait_until),
        (CallState::Admitted, None),
        "a refused wait changes nothing"
    );

    let mut events = backend.subscribe(&[Channel::Call(call.call_id)]).await?;
    assert_eq!(
        backend.wait_one(&call.call_id, wait_until, None).await?,
        new_move(&call, CallState::Admitted, CallState::Waiting),
        "waiting moves the call from ADMITTED to WAITING and moves no attempt"
    );
    await_event(
        &mut events,
        &Event::CallChanged {
            call_id: call.call_id,
            state: CallState::Waiting,
        },
    )
    .await?;
    let waiting = record_of(backend, &call.call_id).await?;
    assert_eq!(
        (waiting.state, waiting.wait_until, branch_state(&waiting)),
        (
            CallState::Waiting,
            Some(wait_until),
            Some(CallState::Waiting)
        ),
        "the call and its branch are WAITING until the end of the wait"
    );

    fixture
        .clock()
        .set(later(conformance_start(), Duration::from_secs(6)))?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
                .await?
        ),
        Vec::new(),
        "waiting removed the Dispatch watchdog"
    );
    assert_eq!(
        claimed_waits(backend).await?,
        Vec::new(),
        "the Wait entry is due at the end of the wait, not before"
    );

    reschedule(&fixture, &call).await?;
    assert_only_admitted_or_waiting_calls_wait(backend, wait_until).await
}

async fn reschedule<B: Backend>(
    fixture: &ConformanceFixture<B>,
    call: &NewCall,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let wait_until = until(call);
    let recheck = later(backend.now().await?, RECHECK);
    assert_eq!(
        backend
            .wait_one(&call.call_id, wait_until, Some(recheck))
            .await?,
        new_move(call, CallState::Waiting, CallState::Waiting),
        "a waiting call is re-scheduled, and still waiting"
    );
    assert_eq!(
        backend
            .wait_one(&call.call_id, wait_until, Some(recheck))
            .await?,
        replay_move(call, CallState::Waiting, CallState::Waiting),
        "the same re-schedule sent again is a replay"
    );
    assert_eq!(
        record_of(backend, &call.call_id).await?.wait_until,
        Some(wait_until),
        "a re-check leaves the end of the wait where it was"
    );
    fixture.clock().set(earlier(recheck, ONE_MICROSECOND))?;
    assert_eq!(
        claimed_waits(backend).await?,
        Vec::new(),
        "the entry moved to the re-check, and is not due before it"
    );
    fixture.clock().set(recheck)?;
    assert_eq!(
        claimed_waits(backend).await?,
        wait_of(call),
        "the Wait entry is due at the re-check"
    );

    let later_recheck = later(recheck, Duration::from_secs(4));
    assert_eq!(
        backend
            .wait_one(&call.call_id, wait_until, Some(later_recheck))
            .await?,
        new_move(call, CallState::Waiting, CallState::Waiting),
        "a call whose entry a reaper holds is re-scheduled all the same"
    );
    fixture.clock().set(later_recheck)?;
    assert_eq!(
        claimed_waits(backend).await?,
        wait_of(call),
        "the re-schedule brought the entry back from the reaper that held it"
    );
    Ok(())
}

async fn assert_only_admitted_or_waiting_calls_wait<B: Backend>(
    backend: &FaultyBackend<B>,
    wait_until: Ts,
) -> Result<(), ConformanceError> {
    let unknown = CallId::generate();
    assert_eq!(
        backend.wait_one(&unknown, wait_until, None).await?,
        Transition::Stale,
        "an unknown call is not waited"
    );
    let queued = new_call(&create(), backend.now().await?);
    queue(backend, &queued).await?;
    assert_eq!(
        backend
            .wait_one(&queued.call_id, until(&queued), None)
            .await?,
        Transition::Stale,
        "a queued call is not waited"
    );
    let cancelled = admitted_call(backend).await?;
    backend
        .cancel(CallSelector::CallId(cancelled.call_id), cancel_request())
        .await?;
    assert_eq!(
        backend
            .wait_one(&cancelled.call_id, until(&cancelled), None)
            .await?,
        Transition::Stale,
        "a completed call is not waited"
    );
    Ok(())
}

pub async fn f100_a_waiting_call_whose_node_died_is_dispatched_by_a_reaper_once_a_responder_appears<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_call(backend).await?;
    let wait_until = until(&call);
    let lease = later(conformance_start(), 2 * RECHECK);
    assert_eq!(
        backend
            .wait_one(&call.call_id, wait_until, Some(lease))
            .await?,
        new_move(&call, CallState::Admitted, CallState::Waiting),
        "the waiting node holds the call with a lease shorter than the wait"
    );

    fixture.clock().set(earlier(lease, ONE_MICROSECOND))?;
    assert_eq!(
        claimed_waits(backend).await?,
        Vec::new(),
        "a node that keeps re-scheduling its lease is never reaped"
    );
    fixture.clock().set(lease)?;
    let first_reaper = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Wait, 10, CLAIM_TTL)
        .await?;
    assert_eq!(
        subjects(&first_reaper),
        wait_of(&call),
        "the waiting node died: its lease ran out and a reaper claims the Wait entry"
    );
    let second_lease = later(lease, Duration::from_secs(2));
    assert_eq!(
        backend
            .wait_one(&call.call_id, wait_until, Some(second_lease))
            .await?,
        new_move(&call, CallState::Waiting, CallState::Waiting),
        "no responder yet and the wait goes on: the reaper re-schedules the call"
    );

    let responder = responder_in(&call, "responder-session", GROUP);
    backend.register(responder.clone()).await?;
    fixture.clock().set(second_lease)?;
    let claim = ClaimId::generate();
    let second_reaper = backend
        .claim_expired(claim.clone(), ExpiryKind::Wait, 10, CLAIM_TTL)
        .await?;
    assert_eq!(
        subjects(&second_reaper),
        wait_of(&call),
        "the re-scheduled entry fires again"
    );
    assert_eq!(
        backend
            .dispatch(&call.call_id, dispatch_to(&group(GROUP), call.deadline()))
            .await?,
        new_move(&call, CallState::Waiting, CallState::Queued),
        "a responder exists: the reaper dispatches the call"
    );
    assert_eq!(
        backend
            .claim_invocations(claim_request(&responder, "claim-1", 10))
            .await?
            .invocations
            .iter()
            .map(|invocation| invocation.attempt_ref.clone())
            .collect::<Vec<_>>(),
        vec![unicast_attempt(call.call_id, 1)],
        "the responder claims the call once"
    );
    backend
        .ack_expired(
            ExpiryKind::Wait,
            &claim,
            &second_reaper
                .iter()
                .map(|expired| expired.id().clone())
                .collect::<Vec<_>>(),
        )
        .await?;
    fixture.clock().set(later(second_lease, 2 * CLAIM_TTL))?;
    assert_eq!(
        claimed_waits(backend).await?,
        Vec::new(),
        "dispatching removed the Wait entry"
    );
    Ok(())
}

pub async fn f151_a_responder_that_appears_takes_the_waiting_call_exactly_once<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = waiting_call(backend).await?;
    let spec = dispatch_to(&group(GROUP), call.deadline());
    let mut queue_events = backend
        .subscribe(&[Channel::Queue {
            op: call.op.clone(),
            group: QueueGroup::Group(group(GROUP)),
        }])
        .await?;

    let answers = concurrently(
        (0..10)
            .map(|_| backend.dispatch(&call.call_id, spec.clone()))
            .collect(),
    )
    .await;
    let mut applied = Vec::new();
    for answer in answers {
        if let Transition::Applied(moved) = answer? {
            applied.push(moved);
        }
    }
    assert_eq!(
        applied,
        vec![Moved {
            made: Made::New,
            call: call_of_moved(
                create(),
                conformance_start(),
                CallState::Waiting,
                CallState::Queued,
                None
            ),
            attempts: Vec::new(),
        }],
        "of ten racing dispatchers exactly one takes the waiting call"
    );
    await_event(
        &mut queue_events,
        &Event::Enqueued {
            op: call.op.clone(),
            group: QueueGroup::Group(group(GROUP)),
        },
    )
    .await?;
    assert_eq!(
        record_of(backend, &call.call_id).await?.state,
        CallState::Queued,
        "the call is QUEUED"
    );
    assert_eq!(
        backend.dispatch(&call.call_id, spec).await?,
        Transition::Stale,
        "a dispatch sent again finds the call queued already"
    );

    let elsewhere = responder_in(&call, "elsewhere-session", "elsewhere");
    let first = responder_in(&call, "first-session", GROUP);
    let second = responder_in(&call, "second-session", GROUP);
    for responder in [&elsewhere, &first, &second] {
        backend.register(responder.clone()).await?;
    }
    assert_eq!(
        backend
            .claim_invocations(claim_request(&elsewhere, "claim-elsewhere", 10))
            .await?,
        Claimed::default(),
        "a responder of another group is not given the call"
    );
    let claims = concurrently(vec![
        backend.claim_invocations(claim_request(&first, "claim-first", 10)),
        backend.claim_invocations(claim_request(&second, "claim-second", 10)),
    ])
    .await;
    let mut claimed = Vec::new();
    for answer in claims {
        claimed.extend(answer?.invocations);
    }
    assert_eq!(
        claimed
            .iter()
            .map(|invocation| invocation.attempt_ref.clone())
            .collect::<Vec<_>>(),
        vec![unicast_attempt(call.call_id, 1)],
        "of two racing responders of its group exactly one is given the call, once"
    );
    assert_eq!(
        record_of(backend, &call.call_id).await?.state,
        CallState::Running,
        "the call runs"
    );
    assert_no_entry_left_but_the_running_ones(&fixture, &call).await
}

/// Waiting left no `Wait` entry behind the dispatch, however late it is looked at.
async fn assert_no_entry_left_but_the_running_ones<B: Backend>(
    fixture: &ConformanceFixture<B>,
    call: &NewCall,
) -> Result<(), ConformanceError> {
    let due = entries_due_for(fixture, call.call_id, long_after_deadline(call)).await?;
    assert!(
        due.iter().all(|(kind, _)| *kind != ExpiryKind::Wait),
        "dispatching removed the Wait entry: {due:?}"
    );
    Ok(())
}

pub async fn f152_a_wait_expires_at_its_end_by_backend_time_and_exactly_one_reaper_ends_it<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_call(backend).await?;
    let wait_until = until(&call);
    let recheck = later(conformance_start(), RECHECK);
    backend
        .wait_one(&call.call_id, wait_until, Some(recheck))
        .await?;

    fixture.clock().set(recheck)?;
    assert_eq!(
        claimed_waits(backend).await?,
        wait_of(&call),
        "the lease re-check is due"
    );
    let waiting = record_of(backend, &call.call_id).await?;
    assert_eq!(
        backend.resolve(wait_expired(call.call_id)).await?,
        Transition::Stale,
        "a re-check is not the end of the wait: the wait has not expired"
    );
    fixture.clock().set(earlier(wait_until, ONE_MICROSECOND))?;
    assert_eq!(
        backend.resolve(wait_expired(call.call_id)).await?,
        Transition::Stale,
        "just before the end of the wait it has not expired"
    );
    assert_eq!(
        record_of(backend, &call.call_id).await?,
        waiting,
        "a stale expiry changes nothing"
    );

    fixture.clock().set(wait_until)?;
    assert_eq!(
        backend.resolve(wait_expired(call.call_id)).await?,
        moved(
            &call,
            Made::New,
            CallState::Waiting,
            CallState::Completed,
            Some(no_responders(call.call_id))
        ),
        "at the end of the wait the call ends NO_RESPONDERS, executed NO, with no attempt made"
    );
    assert_eq!(
        record_of(backend, &call.call_id).await?.outcome,
        Some(no_responders(call.call_id)),
        "the record keeps the outcome"
    );
    assert_eq!(
        backend.resolve(wait_expired(call.call_id)).await?,
        Transition::Stale,
        "an expiry sent again finds the call completed"
    );
    assert_no_entry_left(&fixture, &call, "an expired wait").await?;

    assert_racing_reapers_end_the_wait_once(&fixture).await?;
    assert_a_wait_expiry_needs_a_waiting_call_and_a_call_target(&fixture).await
}

async fn assert_racing_reapers_end_the_wait_once<B: Backend>(
    fixture: &ConformanceFixture<B>,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let raced = waiting_call(backend).await?;
    fixture.clock().set(until(&raced))?;
    let answers = concurrently(
        (0..20)
            .map(|_| backend.resolve(wait_expired(raced.call_id)))
            .collect(),
    )
    .await;
    let mut applied = 0;
    for answer in answers {
        if matches!(answer?, Transition::Applied(_)) {
            applied += 1;
        }
    }
    assert_eq!(
        applied, 1,
        "of twenty racing reapers exactly one ends the wait"
    );
    Ok(())
}

async fn assert_a_wait_expiry_needs_a_waiting_call_and_a_call_target<B: Backend>(
    fixture: &ConformanceFixture<B>,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let refused = waiting_call(backend).await?;
    fixture.clock().set(until(&refused))?;
    for (what, resolve) in [
        (
            "an attempt target",
            Resolve {
                reason: ResolveReason::WaitExpired,
                target: ResolveTarget::Attempt(unicast_attempt(refused.call_id, 1)),
                next: Next::Final,
            },
        ),
        (
            "a continuation that stops an attempt",
            Resolve {
                reason: ResolveReason::WaitExpired,
                target: ResolveTarget::Call(refused.call_id),
                next: Next::Stop {
                    pending_outcome: decided(OutcomeCode::NoResponders, ""),
                },
            },
        ),
    ] {
        assert!(
            matches!(
                backend.resolve(resolve).await,
                Err(BackendError::Invalid { .. })
            ),
            "{what} is invalid for a wait expiry"
        );
    }
    assert_eq!(
        record_of(backend, &refused.call_id).await?.state,
        CallState::Waiting,
        "a refused expiry changes nothing"
    );
    assert_eq!(
        backend.resolve(wait_expired(CallId::generate())).await?,
        Transition::Stale,
        "an unknown call has no wait to expire"
    );
    let admitted = admitted_call(backend).await?;
    assert_eq!(
        backend.resolve(wait_expired(admitted.call_id)).await?,
        Transition::Stale,
        "a call that never waited has no wait to expire"
    );
    Ok(())
}

pub async fn f153_the_deadline_cancel_and_failure_outrank_the_wait_and_remove_its_entry<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = admitted_call(backend).await?;
    backend
        .wait_one(&call.call_id, call.deadline(), None)
        .await?;
    fixture.clock().set(call.deadline())?;
    assert_eq!(
        backend.resolve(wait_expired(call.call_id)).await?,
        Transition::Stale,
        "a wait that ends with the deadline is left to the deadline"
    );
    assert_eq!(
        backend.resolve(deadline_of(call.call_id)).await?,
        moved(
            &call,
            Made::New,
            CallState::Waiting,
            CallState::Completed,
            Some(call_outcome(
                call.call_id,
                OutcomeCode::DeadlineExceeded,
                Executed::No,
                0
            ))
        ),
        "the deadline ends the waiting call DEADLINE_EXCEEDED, executed NO"
    );
    assert_no_entry_left(&fixture, &call, "a waiting call at its deadline").await?;

    let late = waiting_call(backend).await?;
    fixture
        .clock()
        .set(later(late.deadline(), Duration::from_secs(1)))?;
    assert_eq!(
        backend.resolve(wait_expired(late.call_id)).await?,
        Transition::Stale,
        "an expiry handled after the deadline is stale: only the deadline decides"
    );
    assert_eq!(
        record_of(backend, &late.call_id).await?.state,
        CallState::Waiting,
        "and changes nothing"
    );

    let cancelled = waiting_call(backend).await?;
    assert_eq!(
        backend
            .cancel(CallSelector::CallId(cancelled.call_id), cancel_request())
            .await?,
        CancelResult::Finished {
            call_id: cancelled.call_id,
            outcome: call_outcome(cancelled.call_id, OutcomeCode::Cancelled, Executed::No, 0),
            moved: Moved {
                made: Made::New,
                call: call_of_moved(
                    create(),
                    admitted_at(&cancelled),
                    CallState::Waiting,
                    CallState::Completed,
                    Some(call_outcome(
                        cancelled.call_id,
                        OutcomeCode::Cancelled,
                        Executed::No,
                        0
                    ))
                ),
                attempts: Vec::new(),
            },
        },
        "a cancel ends the waiting call CANCELLED, executed NO"
    );
    assert_no_entry_left(&fixture, &cancelled, "a cancelled waiting call").await?;

    let failed = waiting_call(backend).await?;
    fixture.clock().set(until(&failed))?;
    let internal = decided(OutcomeCode::Internal, "");
    let ended = call_outcome(failed.call_id, OutcomeCode::Internal, Executed::No, 0);
    assert_eq!(
        backend
            .resolve(of_unclaimed(
                ResolveReason::Fail { outcome: internal },
                failed.call_id,
                1,
                Next::Final,
            ))
            .await?,
        moved(
            &failed,
            Made::New,
            CallState::Waiting,
            CallState::Completed,
            Some(ended)
        ),
        "an outcome the core decides ends the waiting call once its wait has ended"
    );
    assert_no_entry_left(&fixture, &failed, "a failed waiting call").await
}

pub async fn f154_an_invocation_queued_for_a_responder_to_appear_expires_at_the_end_of_the_wait<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let at_least_once = |call: &mut NewCall| {
        if let Some(policy) = call.record.policy.as_mut() {
            policy.delivery = Delivery::AtLeastOnce.into();
        }
    };
    let mut taken = new_call(&create(), conformance_start());
    at_least_once(&mut taken);
    let mut expired = new_call(&create(), conformance_start());
    at_least_once(&mut expired);
    let wait_until = until(&taken);
    for call in [&taken, &expired] {
        backend.admit(call.clone()).await?;
        assert!(
            matches!(
                backend
                    .dispatch(&call.call_id, dispatch_to(&group(GROUP), wait_until))
                    .await?,
                Transition::Applied(_)
            ),
            "the invocation is queued with no responder to take it"
        );
    }

    fixture.clock().set(later(conformance_start(), RECHECK))?;
    let responder = responder_in(&taken, "late-responder", GROUP);
    backend.register(responder.clone()).await?;
    let claimed = backend
        .claim_invocations(claim_request(&responder, "claim-1", 1))
        .await?;
    assert_eq!(
        claimed
            .invocations
            .iter()
            .map(|invocation| invocation.attempt_ref.clone())
            .collect::<Vec<_>>(),
        vec![unicast_attempt(taken.call_id, 1)],
        "a responder that appears while the invocation waits is given the oldest"
    );

    fixture.clock().set(earlier(wait_until, ONE_MICROSECOND))?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::Queue, 10, CLAIM_TTL)
                .await?
        ),
        Vec::new(),
        "the invocation waits until the end of the wait"
    );
    fixture.clock().set(wait_until)?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::Queue, 10, CLAIM_TTL)
                .await?
        ),
        vec![(
            ExpiryKind::Queue,
            ExpirySubject::Attempt(unicast_attempt(expired.call_id, 1))
        )],
        "at the end of the wait the unclaimed invocation expires, the claimed one does not"
    );
    assert_eq!(
        backend
            .resolve(Resolve {
                reason: ResolveReason::QueueExpired {
                    outcome: decided(OutcomeCode::NoResponders, ""),
                },
                target: ResolveTarget::Attempt(unicast_attempt(expired.call_id, 1)),
                next: Next::Final,
            })
            .await?,
        moved(
            &expired,
            Made::New,
            CallState::Queued,
            CallState::Completed,
            Some(call_outcome(
                expired.call_id,
                OutcomeCode::NoResponders,
                Executed::No,
                1
            ))
        ),
        "and the call ends NO_RESPONDERS, executed NO"
    );
    assert_eq!(
        backend
            .claim_invocations(claim_request(&responder, "claim-2", 1))
            .await?,
        Claimed::default(),
        "an expired invocation is never given to a responder"
    );
    Ok(())
}

pub async fn f155_a_waiting_call_holds_its_concurrency_slot_until_it_ends<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for how in [WaitEnd::Expiry, WaitEnd::Cancel] {
        let fixture = ConformanceFixture::new(factory).await?;
        let backend = fixture.backend();
        let at_most_one = || vec![slots("user-reports", "alice", 1)];
        let (call, answer) = admit_under(backend, at_most_one()).await?;
        assert!(
            matches!(answer, crate::types::Admission::Admitted { .. }),
            "{how:?}: the first call takes the slot"
        );
        backend.wait_one(&call.call_id, until(&call), None).await?;

        let (refused, answer) = admit_under(backend, at_most_one()).await?;
        assert_eq!(
            answer,
            throttled("user-reports", Duration::ZERO),
            "{how:?}: a call that waits for a responder still holds its slot"
        );
        assert_eq!(
            backend.call(&refused.call_id).await?,
            None,
            "{how:?}: and the throttled call was not made"
        );

        match how {
            WaitEnd::Expiry => {
                fixture.clock().set(until(&call))?;
                backend.resolve(wait_expired(call.call_id)).await?;
            }
            WaitEnd::Cancel => {
                backend
                    .cancel(CallSelector::CallId(call.call_id), cancel_request())
                    .await?;
            }
        }
        let (freed, answer) = admit_under(backend, at_most_one()).await?;
        assert!(
            matches!(answer, crate::types::Admission::Admitted { call_id, .. } if call_id == freed.call_id),
            "{how:?}: the slot is free once the wait ended the call"
        );
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
enum WaitEnd {
    Expiry,
    Cancel,
}

pub async fn f156_a_waiting_call_keeps_its_dedup_record_in_flight_until_it_ends<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = idempotent(conformance_start(), "request-a");
    backend.admit(call.clone()).await?;
    backend.wait_one(&call.call_id, until(&call), None).await?;

    let duplicate = idempotent(conformance_start(), "request-a");
    assert_eq!(
        backend.admit(duplicate).await?,
        attached(&call, in_flight()),
        "a duplicate of a call that waits attaches to it: its record is in flight"
    );
    assert_eq!(
        record(backend, &call.op).await?.map(|record| record.state),
        Some(in_flight()),
        "the record stays in flight while the call waits"
    );

    fixture.clock().set(call.test_time_at(until(&call)))?;
    assert!(
        matches!(
            backend.resolve(wait_expired(call.call_id)).await?,
            Transition::Applied(_)
        ),
        "the wait ends NO_RESPONDERS"
    );
    assert_eq!(
        record(backend, &call.op).await?,
        None,
        "an outcome that executed nothing releases the record"
    );
    let again = idempotent(backend.now().await?, "request-a");
    assert_eq!(
        backend.admit(again.clone()).await?,
        super::dedup::admitted(&again),
        "the same key makes a new call"
    );
    Ok(())
}

pub async fn f157_a_wait_whose_answer_was_lost_reports_a_replay_and_one_not_executed_changes_nothing<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();

    let lost = admitted_call(backend).await?;
    fixture.faults().duplicate(1);
    assert_eq!(
        backend.wait_one(&lost.call_id, until(&lost), None).await?,
        replay_move(&lost, CallState::Waiting, CallState::Waiting),
        "a wait executed twice, as after a lost answer, reports the replay of the wait it made"
    );
    assert_eq!(
        record_of(backend, &lost.call_id).await?.state,
        CallState::Waiting,
        "the call waits once"
    );
    let recheck = later(conformance_start(), RECHECK);
    fixture.faults().duplicate(1);
    assert_eq!(
        backend
            .wait_one(&lost.call_id, until(&lost), Some(recheck))
            .await?,
        replay_move(&lost, CallState::Waiting, CallState::Waiting),
        "so does a re-schedule"
    );
    fixture.clock().set(recheck)?;
    assert_eq!(
        claimed_waits(backend).await?,
        wait_of(&lost),
        "the entry is scheduled once, at the re-check"
    );

    let refused = admitted_call(backend).await?;
    fixture.faults().make_unavailable(1);
    assert!(
        matches!(
            backend
                .wait_one(&refused.call_id, until(&refused), None)
                .await,
            Err(BackendError::NotExecuted { .. })
        ),
        "a wait refused as unavailable did not execute"
    );
    assert_eq!(
        record_of(backend, &refused.call_id).await?.state,
        CallState::Admitted,
        "and the call has not waited"
    );
    assert_eq!(
        backend
            .wait_one(&refused.call_id, until(&refused), None)
            .await?,
        new_move(&refused, CallState::Admitted, CallState::Waiting),
        "sent again it makes the wait"
    );
    Ok(())
}

pub async fn f158_a_dispatch_or_claim_of_a_waiting_call_whose_answer_was_lost_takes_effect_once<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = waiting_call(backend).await?;
    let responder = responder_in(&call, "responder-session", GROUP);
    backend.register(responder.clone()).await?;

    fixture.faults().duplicate(1);
    assert_eq!(
        backend
            .dispatch(&call.call_id, dispatch_to(&group(GROUP), call.deadline()))
            .await?,
        Transition::Stale,
        "a dispatch executed twice finds its precondition gone the second time"
    );
    assert_eq!(
        record_of(backend, &call.call_id).await?.state,
        CallState::Queued,
        "the first execution queued the call"
    );

    fixture.faults().duplicate(1);
    let claimed = backend
        .claim_invocations(claim_request(&responder, "claim-1", 10))
        .await?;
    assert_eq!(
        claimed
            .invocations
            .iter()
            .map(|invocation| invocation.attempt_ref.clone())
            .collect::<Vec<_>>(),
        vec![unicast_attempt(call.call_id, 1)],
        "a claim executed twice returns the one invocation again"
    );
    let running = record_of(backend, &call.call_id).await?;
    assert_eq!(
        (running.state, attempts_made(&running)),
        (CallState::Running, Some(1)),
        "the call runs one attempt"
    );
    assert_eq!(
        backend
            .claim_invocations(claim_request(&responder, "claim-2", 10))
            .await?,
        Claimed::default(),
        "and no other claim is given it"
    );
    Ok(())
}
