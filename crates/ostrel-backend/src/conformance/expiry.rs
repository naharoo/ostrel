use std::time::Duration;
use crate::conformance::samples::SampleDeadline as _;

use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, OutcomeCode};
use ostrel_values::NodeId;

use super::events::await_event;
use super::samples::{
    ATTEMPT_LEASE_TTL, DISPATCH_GRACE, RESULT_RETENTION, claim_request, dispatch_to, earlier,
    group, later, new_call, nobody, node, op, registration, session, subjects, unicast_attempt,
};
use super::scenarios::{
    CLAIM_TTL, GROUP, call_outcome, decided, entries_due_for, long_after_deadline, ok_result,
    queue, record_of, run,
};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::types::{
    AttemptProgress, CallSelector, CallState, CancelRequest, CancelResult, Channel, ClaimId,
    Completion, Event, Expired, ExpiryId, ExpiryKind, ExpirySubject, NewCall, Next, Registration,
    Resolve, ResolveReason, ResolveTarget, SweepKind, Transition,
};
use crate::{Backend, BackendError};

const ONE_MICROSECOND: Duration = Duration::from_micros(1);
const NODE_TTL: Duration = Duration::from_secs(15);
const QUEUE_TTL: Duration = Duration::from_secs(5);

fn create() -> ostrel_gateway_proto::identifiers::OpId {
    op("acme.orders.v1.Orders/Create")
}

fn ids(claimed: &[Expired]) -> Vec<ExpiryId> {
    claimed.iter().map(|expired| expired.id().clone()).collect()
}

fn queue_expired(
    attempt: ostrel_gateway_proto::identifiers::AttemptRef,
    code: OutcomeCode,
) -> Resolve {
    Resolve {
        reason: ResolveReason::QueueExpired {
            outcome: decided(code, ""),
        },
        target: ResolveTarget::Attempt(attempt),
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

fn cancel_request() -> CancelRequest {
    CancelRequest {
        reason: "caller gave up".to_owned(),
        by: "client-a".to_owned(),
    }
}

fn responder_of(call: &NewCall) -> Registration {
    registration(
        &session("responder-session"),
        NodeId::generate(),
        &group(GROUP),
        std::slice::from_ref(&call.op),
    )
}

pub async fn f59_a_claimed_expiry_entry_is_hidden_for_its_claim_ttl_and_reappears_unless_acked<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let first = new_call(&create(), conformance_start());
    let second = new_call(&create(), conformance_start());
    backend.admit(first.clone()).await?;
    fixture.clock().advance(ONE_MICROSECOND)?;
    backend.admit(second.clone()).await?;
    let first_due = later(conformance_start(), DISPATCH_GRACE);
    let dispatch_of = |call: &NewCall| (ExpiryKind::Dispatch, ExpirySubject::Call(call.call_id));

    fixture.clock().set(later(first_due, ONE_MICROSECOND))?;
    let claimed_first = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 1, CLAIM_TTL)
        .await?;
    assert_eq!(
        subjects(&claimed_first),
        vec![dispatch_of(&first)],
        "a claim takes at most its batch, earliest due first"
    );
    let second_claimed_at = fixture.clock().advance(Duration::from_secs(1))?;
    let claimed_second = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await?;
    assert_eq!(
        subjects(&claimed_second),
        vec![dispatch_of(&second)],
        "a claimed entry is hidden from other reapers"
    );

    let first_reappears = later(later(first_due, ONE_MICROSECOND), CLAIM_TTL);
    fixture
        .clock()
        .set(earlier(first_reappears, ONE_MICROSECOND))?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
                .await?
        ),
        Vec::new(),
        "an entry stays hidden for its whole claim ttl"
    );
    fixture.clock().set(first_reappears)?;
    let reclaiming = ClaimId::generate();
    let reclaimed_first = backend
        .claim_expired(reclaiming.clone(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await?;
    assert_eq!(
        subjects(&reclaimed_first),
        vec![dispatch_of(&first)],
        "an entry nobody acted on reappears once its claim ttl ends, as its reaper may have died"
    );

    backend
        .ack_expired(ExpiryKind::Dispatch, &reclaiming, &ids(&reclaimed_first))
        .await?;
    fixture
        .clock()
        .set(later(later(second_claimed_at, CLAIM_TTL), CLAIM_TTL))?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
                .await?
        ),
        vec![dispatch_of(&second)],
        "an acked entry never reappears; an entry nobody acked keeps reappearing"
    );
    Ok(())
}

/// The claim that took the due `AttemptLease` entries of two reapers claiming at once, and what it took.
async fn claimed_by_one_of_two_racing_reapers<B: Backend>(
    backend: &FaultyBackend<B>,
) -> Result<(ClaimId, Vec<Expired>), ConformanceError> {
    let first_claim = ClaimId::generate();
    let second_claim = ClaimId::generate();
    let (first_reaper, second_reaper) = tokio::join!(
        backend.claim_expired(first_claim.clone(), ExpiryKind::AttemptLease, 10, CLAIM_TTL),
        backend.claim_expired(
            second_claim.clone(),
            ExpiryKind::AttemptLease,
            10,
            CLAIM_TTL
        ),
    );
    let (first_reaper, second_reaper) = (first_reaper?, second_reaper?);
    let claim = if first_reaper.is_empty() {
        second_claim
    } else {
        first_claim
    };
    let mut claimed = first_reaper;
    claimed.extend(second_reaper);
    Ok((claim, claimed))
}

pub async fn f60_parallel_reapers_never_both_transition_an_expired_entry<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    let queued = new_call(&create(), conformance_start());
    backend.admit(queued.clone()).await?;
    backend
        .dispatch(
            &queued.call_id,
            dispatch_to(&group(GROUP), later(conformance_start(), QUEUE_TTL)),
        )
        .await?;
    fixture
        .clock()
        .set(later(running.invocation.lease_expires_at, ONE_MICROSECOND))?;

    let (claim, claimed) = claimed_by_one_of_two_racing_reapers(backend).await?;
    assert_eq!(
        subjects(&claimed),
        vec![(
            ExpiryKind::AttemptLease,
            ExpirySubject::Attempt(running.attempt())
        )],
        "exactly one of two racing reapers claims a due entry"
    );

    let lost = Resolve {
        reason: ResolveReason::AttemptLost,
        target: ResolveTarget::Attempt(running.attempt()),
        next: Next::Final,
    };
    let (first, second) = tokio::join!(backend.resolve(lost.clone()), backend.resolve(lost));
    let mut applied = vec![
        matches!(first?, Transition::Applied(_)),
        matches!(second?, Transition::Applied(_)),
    ];
    applied.sort_unstable();
    assert_eq!(
        applied,
        vec![false, true],
        "of two reapers handling the same lost lease, one transitions the call and the other finds it stale"
    );
    backend
        .ack_expired(ExpiryKind::AttemptLease, &claim, &ids(&claimed))
        .await?;

    let expired_queue = queue_expired(
        unicast_attempt(queued.call_id, 1),
        OutcomeCode::NoResponders,
    );
    let (first, second) = tokio::join!(
        backend.resolve(expired_queue.clone()),
        backend.resolve(expired_queue)
    );
    let mut applied = vec![
        matches!(first?, Transition::Applied(_)),
        matches!(second?, Transition::Applied(_)),
    ];
    applied.sort_unstable();
    assert_eq!(
        applied,
        vec![false, true],
        "of two reapers handling the same queue expiry, one completes the call"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?.outcome,
        Some(call_outcome(
            running.call_id(),
            OutcomeCode::ResponderLost,
            Executed::Unknown,
            1
        )),
        "the lost lease ended the call once"
    );
    assert_eq!(
        record_of(backend, &queued.call_id).await?.outcome,
        Some(call_outcome(
            queued.call_id,
            OutcomeCode::NoResponders,
            Executed::No,
            1
        )),
        "the queue expiry ended the call once"
    );
    Ok(())
}

pub async fn f61_ack_expired_removes_entries_without_acting_on_their_subjects<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let gone = node("1.0.0");
    backend.node_heartbeat(&gone, NODE_TTL).await?;
    let call = NewCall {
        timeout: NODE_TTL,
        ..new_call(&create(), conformance_start())
    };
    backend.admit(call.clone()).await?;
    let admitted = record_of(backend, &call.call_id).await?;
    fixture.clock().set(later(conformance_start(), NODE_TTL))?;
    let node_lease_claim = ClaimId::generate();
    let deadline_claim = ClaimId::generate();
    let node_leases = backend
        .claim_expired(
            node_lease_claim.clone(),
            ExpiryKind::NodeLease,
            10,
            CLAIM_TTL,
        )
        .await?;
    let deadlines = backend
        .claim_expired(
            deadline_claim.clone(),
            ExpiryKind::CallDeadline,
            10,
            CLAIM_TTL,
        )
        .await?;
    assert_eq!(
        (subjects(&node_leases), subjects(&deadlines)),
        (
            vec![(ExpiryKind::NodeLease, ExpirySubject::Node(gone.node_id))],
            vec![(ExpiryKind::CallDeadline, ExpirySubject::Call(call.call_id))]
        ),
        "the node lease and the call deadline are due"
    );

    backend
        .ack_expired(ExpiryKind::NodeLease, &node_lease_claim, &[])
        .await?;
    backend
        .ack_expired(ExpiryKind::NodeLease, &deadline_claim, &ids(&deadlines))
        .await?;
    backend
        .ack_expired(ExpiryKind::NodeLease, &node_lease_claim, &ids(&node_leases))
        .await?;
    backend
        .ack_expired(ExpiryKind::NodeLease, &node_lease_claim, &ids(&node_leases))
        .await?;

    assert_eq!(
        record_of(backend, &call.call_id).await?,
        admitted,
        "acking entries changes no call"
    );
    fixture
        .clock()
        .set(later(later(conformance_start(), NODE_TTL), CLAIM_TTL))?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::NodeLease, 10, CLAIM_TTL)
                .await?
        ),
        Vec::new(),
        "an acked entry is removed, and acking it again changes nothing"
    );
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::CallDeadline, 10, CLAIM_TTL)
                .await?
        ),
        vec![(ExpiryKind::CallDeadline, ExpirySubject::Call(call.call_id))],
        "acking an id under another kind removes nothing of this kind"
    );

    backend.node_heartbeat(&gone, NODE_TTL).await?;
    fixture.clock().advance(NODE_TTL)?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::NodeLease, 10, CLAIM_TTL)
                .await?
        ),
        vec![(ExpiryKind::NodeLease, ExpirySubject::Node(gone.node_id))],
        "a node heartbeating again after its entry was acked gets a new entry"
    );
    Ok(())
}

/// The kinds of record the Backend keeps for the calls, registrations and nodes of request-response calls.
const SWEPT_KINDS: [SweepKind; 4] = [
    SweepKind::Calls,
    SweepKind::Results,
    SweepKind::Registrations,
    SweepKind::Nodes,
];

async fn assert_nothing_more_to_sweep<B: Backend>(
    backend: &FaultyBackend<B>,
    why: &str,
) -> Result<(), ConformanceError> {
    for kind in SWEPT_KINDS {
        assert_eq!(backend.sweep(kind, 10).await?, 0, "{kind:?}: {why}");
    }
    Ok(())
}

pub async fn f62_sweep_removes_only_expired_records_of_its_kind<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let first_node = node("1.0.0");
    let second_node = node("1.0.0");
    backend.node_heartbeat(&first_node, NODE_TTL).await?;
    backend.node_heartbeat(&second_node, NODE_TTL).await?;
    let first_responder = responder_of(&new_call(&create(), conformance_start()));
    backend.register(first_responder.clone()).await?;
    let completed = new_call(&create(), conformance_start());
    backend.admit(completed.clone()).await?;
    backend
        .cancel(CallSelector::CallId(completed.call_id), cancel_request())
        .await?;
    let queued = new_call(&create(), conformance_start());
    queue(backend, &queued).await?;

    assert_nothing_more_to_sweep(backend, "nothing has expired yet").await?;

    let completed_expires_at = later(conformance_start(), RESULT_RETENTION);
    fixture
        .clock()
        .set(earlier(completed_expires_at, ONE_MICROSECOND))?;
    let live_node = node("1.0.0");
    backend.node_heartbeat(&live_node, NODE_TTL).await?;
    let live_responder = responder_of(&queued);
    backend.register(live_responder.clone()).await?;

    assert_eq!(
        backend.sweep(SweepKind::Nodes, 1).await?,
        1,
        "a sweep removes at most its batch"
    );
    assert_eq!(
        backend.sweep(SweepKind::Nodes, 10).await?,
        1,
        "the next sweep removes the rest of the dead nodes"
    );
    assert_eq!(
        backend.sweep(SweepKind::Registrations, 10).await?,
        1,
        "the expired registration is removed"
    );
    assert_eq!(
        (
            backend.sweep(SweepKind::Results, 10).await?,
            backend.sweep(SweepKind::Calls, 10).await?
        ),
        (0, 0),
        "a completed call and its result are kept until the call expires"
    );
    assert_nothing_more_to_sweep(backend, "sweeping again removes nothing more").await?;
    assert_eq!(
        (
            super::nodes::without_lease_ends(backend.nodes().await?),
            backend
                .members(&create(), &nobody())
                .await?
                .iter()
                .map(|info| info.live_registrations)
                .collect::<Vec<_>>()
        ),
        (vec![live_node], vec![1]),
        "the live node and the live registration are kept"
    );

    fixture.clock().set(completed_expires_at)?;
    assert_eq!(
        (
            backend.sweep(SweepKind::Results, 10).await?,
            backend.sweep(SweepKind::Calls, 10).await?
        ),
        (1, 1),
        "the completed call and its result are removed once the call expires"
    );
    assert_eq!(
        record_of(backend, &queued.call_id).await?.state,
        CallState::Queued,
        "a call that is not completed is never swept, though its deadline passed long ago"
    );
    for kind in SWEPT_KINDS {
        let rejected = backend.sweep(kind, 0).await;
        assert!(
            matches!(rejected, Err(BackendError::Invalid { .. })),
            "{kind:?}: a sweep of no records is invalid: {rejected:?}"
        );
    }
    Ok(())
}

pub async fn f63_every_record_is_absent_once_expired_without_a_sweep<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let gone = node("1.0.0");
    backend.node_heartbeat(&gone, NODE_TTL).await?;
    let running = run(&fixture, new_call(&create(), conformance_start())).await?;
    let attempt = running.attempt();
    let completed_at = fixture.clock().advance(Duration::from_secs(1))?;
    let completion = backend
        .complete(&attempt, ok_result("done"), Next::Final)
        .await?;
    let expires_at = later(completed_at, RESULT_RETENTION);

    fixture.clock().set(earlier(expires_at, ONE_MICROSECOND))?;
    assert_eq!(
        (
            backend
                .call(&running.call_id())
                .await?
                .map(|record| record.state),
            backend.result(&running.call_id()).await?.is_some(),
        ),
        (Some(CallState::Completed), true),
        "a completed call and its result are there until the call expires"
    );
    assert_eq!(
        (
            super::nodes::without_lease_ends(backend.nodes().await?),
            backend.members(&running.call.op, &nobody()).await?
        ),
        (Vec::new(), Vec::new()),
        "a node and a registration whose leases ended are absent without a sweep"
    );

    fixture.clock().set(expires_at)?;
    assert_eq!(
        backend.call(&running.call_id()).await?,
        None,
        "a call is absent once it expires, without a sweep"
    );
    assert_eq!(
        backend.result(&running.call_id()).await?,
        None,
        "its result is absent too"
    );
    assert_eq!(
        backend
            .complete(&attempt, ok_result("done"), Next::Final)
            .await?,
        Completion::Gone,
        "a replayed result of an expired call is gone, not {completion:?} again"
    );
    assert_eq!(
        backend
            .cancel(CallSelector::CallId(running.call_id()), cancel_request())
            .await?,
        CancelResult::NotFound,
        "an expired call cannot be cancelled"
    );
    assert_eq!(
        backend.resolve(deadline_of(running.call_id())).await?,
        Transition::Stale,
        "resolving an expired call is stale"
    );
    assert_eq!(
        backend
            .progress(&[AttemptProgress {
                attempt_ref: attempt,
                session_id: running.responder.session_id.clone(),
                node_id: running.responder.node_id,
                lease_ttl: ATTEMPT_LEASE_TTL,
                progress: None,
            }])
            .await?,
        vec![crate::types::AttemptState::Gone],
        "an attempt of an expired call is gone"
    );
    let readmitted_at = backend.now().await?;
    assert_eq!(
        backend.admit(running.call.clone()).await?,
        super::samples::admission_of(&running.call, crate::types::Made::New, readmitted_at),
        "the call id of an expired call is free to admit again"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?.state,
        CallState::Admitted,
        "admitting it again starts a new call"
    );
    Ok(())
}

pub async fn f73_the_dispatch_watchdog_dispatches_a_call_its_admitting_node_left_admitted<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    backend.admit(call.clone()).await?;
    let watchdog_due = later(conformance_start(), DISPATCH_GRACE);

    fixture
        .clock()
        .set(earlier(watchdog_due, ONE_MICROSECOND))?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
                .await?
        ),
        Vec::new(),
        "the watchdog is not due within the dispatch grace"
    );

    fixture.clock().set(watchdog_due)?;
    fixture.faults().drop_claims(1);
    assert_eq!(
        backend
            .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
            .await?,
        Vec::new(),
        "the first reaper dies right after claiming the watchdog"
    );
    let reclaimed_at = later(watchdog_due, CLAIM_TTL);
    fixture.clock().set(reclaimed_at)?;
    let claim = ClaimId::generate();
    let claimed = backend
        .claim_expired(claim.clone(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
        .await?;
    assert_eq!(
        subjects(&claimed),
        vec![(ExpiryKind::Dispatch, ExpirySubject::Call(call.call_id))],
        "another reaper claims the watchdog once the dead reaper's claim ends"
    );
    let spec = dispatch_to(&group(GROUP), call.deadline());
    assert!(
        matches!(
            backend.dispatch(&call.call_id, spec.clone()).await?,
            Transition::Applied(_)
        ),
        "the reaper dispatches the call left ADMITTED"
    );
    assert_eq!(
        record_of(backend, &call.call_id).await?.state,
        CallState::Queued,
        "the call is QUEUED"
    );
    let responder = responder_of(&call);
    backend.register(responder.clone()).await?;
    assert_eq!(
        backend
            .claim_invocations(claim_request(&responder, "claim-1", 10))
            .await?
            .invocations
            .len(),
        1,
        "the watchdog's dispatch queued exactly one invocation"
    );
    assert_eq!(
        backend.dispatch(&call.call_id, spec).await?,
        Transition::Stale,
        "a late reaper finds the dispatch stale"
    );
    backend
        .ack_expired(ExpiryKind::Dispatch, &claim, &ids(&claimed))
        .await?;

    fixture.clock().set(later(reclaimed_at, CLAIM_TTL))?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
                .await?
        ),
        Vec::new(),
        "dispatching removed the watchdog"
    );
    Ok(())
}

/// Asserts that a `Queue` entry handled once Backend time reached `call`'s deadline changes nothing and leaves
/// the outcome to the deadline handling.
async fn assert_queue_expiry_defers_to_the_deadline<B: Backend>(
    fixture: &ConformanceFixture<B>,
    call: &NewCall,
    what: &str,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let claim = ClaimId::generate();
    let claimed = backend
        .claim_expired(claim.clone(), ExpiryKind::Queue, 10, CLAIM_TTL)
        .await?;
    assert_eq!(
        subjects(&claimed),
        vec![(
            ExpiryKind::Queue,
            ExpirySubject::Attempt(unicast_attempt(call.call_id, 1))
        )],
        "{what}: the Queue entry is due"
    );
    let queued = record_of(backend, &call.call_id).await?;
    assert_eq!(
        backend
            .resolve(queue_expired(
                unicast_attempt(call.call_id, 1),
                OutcomeCode::Overloaded
            ))
            .await?,
        Transition::Stale,
        "{what}: the queue expiry is stale once the deadline has come"
    );
    assert_eq!(
        record_of(backend, &call.call_id).await?,
        queued,
        "{what}: the stale queue expiry changes nothing"
    );
    backend
        .ack_expired(ExpiryKind::Queue, &claim, &ids(&claimed))
        .await?;

    assert!(
        matches!(
            backend.resolve(deadline_of(call.call_id)).await?,
            Transition::Applied(_)
        ),
        "{what}: the deadline handling decides"
    );
    assert_eq!(
        record_of(backend, &call.call_id).await?.outcome,
        Some(call_outcome(
            call.call_id,
            OutcomeCode::DeadlineExceeded,
            Executed::No,
            1
        )),
        "{what}: the call ends DEADLINE_EXCEEDED, not with the queue expiry's outcome"
    );
    Ok(())
}

pub async fn f99_a_queue_expiry_at_the_deadline_defers_to_deadline_handling<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    queue(backend, &call).await?;

    fixture.clock().set(call.deadline())?;

    assert_queue_expiry_defers_to_the_deadline(
        &fixture,
        &call,
        "a queue expiry equal to the deadline",
    )
    .await
}

pub async fn f103_a_queue_expiry_handled_after_the_deadline_defers_to_deadline_handling<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let late = new_call(&create(), conformance_start());
    backend.admit(late.clone()).await?;
    backend
        .dispatch(
            &late.call_id,
            dispatch_to(&group(GROUP), later(conformance_start(), QUEUE_TTL)),
        )
        .await?;
    let in_time = new_call(&create(), conformance_start());
    backend.admit(in_time.clone()).await?;
    backend
        .dispatch(
            &in_time.call_id,
            dispatch_to(&group(GROUP), later(conformance_start(), QUEUE_TTL)),
        )
        .await?;

    fixture
        .clock()
        .set(earlier(in_time.deadline(), ONE_MICROSECOND))?;
    assert!(
        matches!(
            backend
                .resolve(queue_expired(
                    unicast_attempt(in_time.call_id, 1),
                    OutcomeCode::Overloaded
                ))
                .await?,
            Transition::Applied(_)
        ),
        "a queue expiry handled just before the deadline applies"
    );

    fixture.clock().set(late.deadline())?;
    assert_queue_expiry_defers_to_the_deadline(
        &fixture,
        &late,
        "a queue expiry handled after the deadline",
    )
    .await
}

/// Asserts that a due queue expiry of an unknown call, a claimed attempt or an attempt never dispatched is stale.
async fn assert_queue_expiries_of_other_attempts_are_stale<B: Backend>(
    backend: &FaultyBackend<B>,
    claimed: &NewCall,
    queued: &NewCall,
) -> Result<(), ConformanceError> {
    let stale = [
        ("an unknown call", unicast_attempt(CallId::generate(), 1)),
        ("a claimed attempt", unicast_attempt(claimed.call_id, 1)),
        (
            "an attempt that was never dispatched",
            unicast_attempt(queued.call_id, 2),
        ),
    ];
    for (what, attempt) in stale {
        assert_eq!(
            backend
                .resolve(queue_expired(attempt, OutcomeCode::Overloaded))
                .await?,
            Transition::Stale,
            "the queue expiry of {what} is stale"
        );
    }
    Ok(())
}

/// Asserts that queue expiries of `queued` with a target, continuation or outcome a queue expiry does not take
/// are invalid and change nothing.
async fn assert_malformed_queue_expiries_are_invalid<B: Backend>(
    backend: &FaultyBackend<B>,
    queued: &NewCall,
) -> Result<(), ConformanceError> {
    let before = record_of(backend, &queued.call_id).await?;
    let of_queued = |code| queue_expired(unicast_attempt(queued.call_id, 1), code);
    let invalid = [
        (
            "a call target",
            Resolve {
                target: ResolveTarget::Call(queued.call_id),
                ..of_queued(OutcomeCode::Overloaded)
            },
        ),
        (
            "a Stop continuation",
            Resolve {
                next: Next::Stop {
                    pending_outcome: decided(OutcomeCode::Overloaded, ""),
                },
                ..of_queued(OutcomeCode::Overloaded)
            },
        ),
        (
            "a DEADLINE_EXCEEDED outcome",
            of_queued(OutcomeCode::DeadlineExceeded),
        ),
        ("an OK outcome", of_queued(OutcomeCode::Ok)),
        ("no outcome code", of_queued(OutcomeCode::Unspecified)),
    ];
    for (what, resolve) in invalid {
        let rejected = backend.resolve(resolve).await;
        assert!(
            matches!(rejected, Err(BackendError::Invalid { .. })),
            "a queue expiry with {what} is invalid: {rejected:?}"
        );
    }
    assert_eq!(
        record_of(backend, &queued.call_id).await?,
        before,
        "invalid queue expiries change nothing"
    );
    Ok(())
}

pub async fn f126_a_queue_expiry_completes_the_queued_call_with_the_cores_outcome<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let queue_expires_at = later(conformance_start(), QUEUE_TTL);
    let claimed = new_call(&create(), conformance_start());
    let overloaded = new_call(&create(), conformance_start());
    let no_responders = new_call(&create(), conformance_start());
    for call in [&claimed, &overloaded, &no_responders] {
        backend.admit(call.clone()).await?;
        backend
            .dispatch(&call.call_id, dispatch_to(&group(GROUP), queue_expires_at))
            .await?;
    }
    let responder = responder_of(&claimed);
    backend.register(responder.clone()).await?;
    fixture.clock().advance(ONE_MICROSECOND)?;
    let claim = backend
        .claim_invocations(claim_request(&responder, "claim-1", 1))
        .await?;
    assert_eq!(claim.invocations.len(), 1, "the oldest is claimed");

    fixture
        .clock()
        .set(earlier(queue_expires_at, ONE_MICROSECOND))?;
    let mut call_events = backend
        .subscribe(&[Channel::Call(overloaded.call_id)])
        .await?;
    assert_eq!(
        backend
            .resolve(queue_expired(
                unicast_attempt(overloaded.call_id, 1),
                OutcomeCode::Overloaded
            ))
            .await?,
        Transition::Stale,
        "a queue expiry before the invocation's queue expiry is stale"
    );

    fixture.clock().set(queue_expires_at)?;
    assert_queue_expiries_of_other_attempts_are_stale(backend, &claimed, &overloaded).await?;
    assert_malformed_queue_expiries_are_invalid(backend, &overloaded).await?;

    for (call, code) in [
        (&overloaded, OutcomeCode::Overloaded),
        (&no_responders, OutcomeCode::NoResponders),
    ] {
        let applied = backend
            .resolve(queue_expired(unicast_attempt(call.call_id, 1), code))
            .await?;
        assert!(
            matches!(applied, Transition::Applied(_)),
            "the queue expiry of a queued call applies"
        );
        assert_eq!(
            backend
                .resolve(queue_expired(unicast_attempt(call.call_id, 1), code))
                .await?,
            Transition::Stale,
            "applying the queue expiry again is stale"
        );
        let record = record_of(backend, &call.call_id).await?;
        let outcome = call_outcome(call.call_id, code, Executed::No, 1);
        assert_eq!(
            (
                record.state,
                record.outcome,
                record
                    .branches
                    .iter()
                    .map(|branch| (branch.state, branch.outcome.clone(), branch.attempts.len()))
                    .collect::<Vec<_>>(),
                record.expires_at,
            ),
            (
                CallState::Completed,
                Some(outcome.clone()),
                vec![(CallState::Completed, Some(outcome), 0)],
                Some(later(queue_expires_at, RESULT_RETENTION)),
            ),
            "the call completes with the core's outcome, never executed, its dispatched attempt counted"
        );
    }
    await_event(
        &mut call_events,
        &Event::CallChanged {
            call_id: overloaded.call_id,
            state: CallState::Completed,
        },
    )
    .await?;
    assert_eq!(
        entries_due_for(
            &fixture,
            overloaded.call_id,
            long_after_deadline(&overloaded)
        )
        .await?,
        Vec::new(),
        "no Queue, Dispatch or CallDeadline entry of the call is left"
    );
    Ok(())
}
