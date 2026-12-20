use std::time::Duration;

use ostrel_gateway_proto::identifiers::AttemptRef;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, OutcomeCode};
use ostrel_values::NodeId;

use super::faults::InjectedFault;
use super::samples::{
    ATTEMPT_LEASE_TTL, claim_request, dispatch_to, group, later, new_call, op, registration,
    session, subjects, unicast_attempt,
};
use super::scenarios::{CLAIM_TTL, GROUP, call_outcome, decided, ok_result, record_of};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::types::{
    Admission, CallSelector, CallState, CancelRequest, CancelResult, ClaimId, Claimed, Completion,
    Expired, ExpiryId, ExpiryKind, ExpirySubject, Made, NewCall, Next, Registration, Resolve,
    ResolveReason, ResolveTarget, StoredResult, SweepKind, Transition,
};
use crate::{Backend, BackendError};

const QUEUE_TTL: Duration = Duration::from_secs(5);

fn create() -> ostrel_gateway_proto::identifiers::OpId {
    op("acme.orders.v1.Orders/Create")
}

fn ids(claimed: &[Expired]) -> Vec<ExpiryId> {
    claimed.iter().map(|expired| expired.id().clone()).collect()
}

fn responder() -> Registration {
    registration(
        &session("responder-session"),
        NodeId::generate(),
        &group(GROUP),
        std::slice::from_ref(&create()),
    )
}

fn queue_expired(attempt: AttemptRef) -> Resolve {
    Resolve {
        reason: ResolveReason::QueueExpired {
            outcome: decided(OutcomeCode::NoResponders, ""),
        },
        target: ResolveTarget::Attempt(attempt),
        next: Next::Final,
    }
}

fn lost(attempt: AttemptRef) -> Resolve {
    Resolve {
        reason: ResolveReason::AttemptLost,
        target: ResolveTarget::Attempt(attempt),
        next: Next::Final,
    }
}

fn cancel_request() -> CancelRequest {
    CancelRequest {
        reason: "caller gave up".to_owned(),
        by: "client-a".to_owned(),
    }
}

fn is_injected_unavailability<T: std::fmt::Debug>(result: &Result<T, BackendError>) -> bool {
    matches!(
        result,
        Err(BackendError::NotExecuted { source })
            if source.downcast_ref::<InjectedFault>() == Some(&InjectedFault::Unavailable)
    )
}

/// The call admitted at the start and queued for [`GROUP`] until [`QUEUE_TTL`] later.
fn briefly_queued() -> NewCall {
    new_call(&create(), conformance_start())
}

pub async fn f66_methods_retried_after_the_backend_was_unavailable_take_effect_once<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = briefly_queued();
    let queue_expires_at = later(conformance_start(), QUEUE_TTL);

    fixture.faults().make_unavailable(2);
    for attempt in 1..=2 {
        let admitted = backend.admit(call.clone()).await;
        assert!(
            is_injected_unavailability(&admitted),
            "admit {attempt} fails as not executed while the Backend is unavailable: {admitted:?}"
        );
    }
    assert_eq!(
        backend.admit(call.clone()).await?,
        Admission::Admitted {
            call_id: call.call_id,
            made: Made::New,
        },
        "admit retried once the Backend recovers admits the call"
    );
    backend
        .dispatch(&call.call_id, dispatch_to(&group(GROUP), queue_expires_at))
        .await?;

    fixture.clock().set(queue_expires_at)?;
    fixture.faults().make_unavailable(1);
    let unavailable_claim = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::Queue, 10, CLAIM_TTL)
        .await;
    assert!(
        is_injected_unavailability(&unavailable_claim),
        "a claim of expired entries fails while the Backend is unavailable: {unavailable_claim:?}"
    );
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
        "the retried claim gets the entry, which the failed one never hid"
    );

    fixture.faults().make_unavailable(1);
    let unavailable_resolve = backend
        .resolve(queue_expired(unicast_attempt(call.call_id, 1)))
        .await;
    assert!(
        is_injected_unavailability(&unavailable_resolve),
        "a resolution fails while the Backend is unavailable: {unavailable_resolve:?}"
    );
    assert!(
        matches!(
            backend
                .resolve(queue_expired(unicast_attempt(call.call_id, 1)))
                .await?,
            Transition::Applied(_)
        ),
        "the retried resolution applies"
    );
    fixture.faults().make_unavailable(1);
    let unavailable_ack = backend
        .ack_expired(ExpiryKind::Queue, &claim, &ids(&claimed))
        .await;
    assert!(
        is_injected_unavailability(&unavailable_ack),
        "an ack fails while the Backend is unavailable: {unavailable_ack:?}"
    );
    backend
        .ack_expired(ExpiryKind::Queue, &claim, &ids(&claimed))
        .await?;
    assert_eq!(
        record_of(backend, &call.call_id).await?.outcome,
        Some(call_outcome(
            call.call_id,
            OutcomeCode::NoResponders,
            Executed::No,
            1
        )),
        "the call ended once, with the queue expiry's outcome"
    );

    fixture
        .clock()
        .set(later(queue_expires_at, super::samples::RESULT_RETENTION))?;
    fixture.faults().make_unavailable(1);
    let unavailable_sweep = backend.sweep(SweepKind::Calls, 10).await;
    assert!(
        is_injected_unavailability(&unavailable_sweep),
        "a sweep fails while the Backend is unavailable: {unavailable_sweep:?}"
    );
    assert_eq!(
        backend.sweep(SweepKind::Calls, 10).await?,
        1,
        "the retried sweep removes the expired call"
    );
    Ok(())
}

pub async fn f67_a_claim_whose_node_died_before_sending_it_ends_by_the_attempt_lease<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    let responder = responder();
    backend.register(responder.clone()).await?;
    backend.admit(call.clone()).await?;
    backend
        .dispatch(&call.call_id, dispatch_to(&group(GROUP), call.deadline))
        .await?;

    fixture.faults().drop_claims(1);
    assert_eq!(
        backend
            .claim_invocations(claim_request(&responder, "claim-1", 1))
            .await?,
        Claimed::default(),
        "the claiming node dies before it sends the invocation"
    );
    assert_eq!(
        record_of(backend, &call.call_id).await?.state,
        CallState::Running,
        "the claim took effect: the attempt runs"
    );
    assert_eq!(
        backend
            .claim_invocations(claim_request(&responder, "claim-2", 1))
            .await?,
        Claimed::default(),
        "the claimed invocation is not handed out again"
    );

    let lease_ends = later(conformance_start(), ATTEMPT_LEASE_TTL);
    fixture.clock().set(lease_ends)?;
    fixture.faults().drop_claims(1);
    assert_eq!(
        backend
            .claim_expired(ClaimId::generate(), ExpiryKind::AttemptLease, 10, CLAIM_TTL)
            .await?,
        Vec::new(),
        "a reaper dies right after claiming the lease expiry"
    );
    fixture.clock().set(later(lease_ends, CLAIM_TTL))?;
    let claimed = backend
        .claim_expired(ClaimId::generate(), ExpiryKind::AttemptLease, 10, CLAIM_TTL)
        .await?;
    assert_eq!(
        subjects(&claimed),
        vec![(
            ExpiryKind::AttemptLease,
            ExpirySubject::Attempt(unicast_attempt(call.call_id, 1))
        )],
        "another reaper claims the lease expiry once the dead reaper's claim ends"
    );
    assert!(
        matches!(
            backend
                .resolve(lost(unicast_attempt(call.call_id, 1)))
                .await?,
            Transition::Applied(_)
        ),
        "the reaper ends the attempt as lost"
    );

    let outcome = call_outcome(
        call.call_id,
        OutcomeCode::ResponderLost,
        Executed::Unknown,
        1,
    );
    let record = record_of(backend, &call.call_id).await?;
    assert_eq!(
        (record.state, record.outcome.clone()),
        (CallState::Completed, Some(outcome.clone())),
        "the call ends RESPONDER_LOST, executed UNKNOWN: whether the handler ran is not known"
    );
    assert_eq!(
        backend.result(&call.call_id).await?,
        Some(StoredResult {
            outcome: Some(outcome),
            payload: Vec::new(),
            branches: Vec::new(),
        }),
        "an attaching caller reads the outcome"
    );
    Ok(())
}

/// Asserts that admitting, dispatching, claiming and completing `call`, each executed twice, take effect once.
async fn assert_a_duplicated_call_lifecycle_takes_effect_once<B: Backend>(
    fixture: &ConformanceFixture<B>,
    completed: &NewCall,
    responder: &Registration,
) -> Result<(), ConformanceError> {
    let backend = fixture.backend();
    let faults = fixture.faults();
    faults.duplicate(1);
    assert_eq!(
        backend.admit(completed.clone()).await?,
        Admission::Admitted {
            call_id: completed.call_id,
            made: Made::Replay,
        },
        "a duplicated admit reports that its second execution replayed the first"
    );
    faults.duplicate(1);
    assert_eq!(
        backend
            .dispatch(
                &completed.call_id,
                dispatch_to(&group(GROUP), completed.deadline)
            )
            .await?,
        Transition::Stale,
        "the retry of a dispatch that took effect finds it stale"
    );
    faults.duplicate(1);
    let claimed = backend
        .claim_invocations(claim_request(responder, "claim-1", 10))
        .await?;
    assert_eq!(
        claimed
            .invocations
            .iter()
            .map(|invocation| invocation.attempt_ref.clone())
            .collect::<Vec<_>>(),
        vec![unicast_attempt(completed.call_id, 1)],
        "a duplicated claim returns the one invocation the dispatch queued"
    );
    faults.duplicate(1);
    assert!(
        matches!(
            backend
                .complete(
                    &unicast_attempt(completed.call_id, 1),
                    ok_result("done"),
                    Next::Final
                )
                .await?,
            Completion::Accepted { is_final: true, .. }
        ),
        "a duplicated result is accepted once"
    );
    assert_eq!(
        record_of(backend, &completed.call_id).await?.outcome,
        Some(call_outcome(
            completed.call_id,
            OutcomeCode::Ok,
            Executed::Yes,
            1
        )),
        "the call completed once"
    );

    Ok(())
}

pub async fn f68_duplicated_method_invocations_have_no_double_effect<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let faults = fixture.faults();
    let completed = new_call(&create(), conformance_start());
    let expired = briefly_queued();
    let cancelled = new_call(&create(), conformance_start());
    let responder = responder();
    backend.register(responder.clone()).await?;

    assert_a_duplicated_call_lifecycle_takes_effect_once(&fixture, &completed, &responder).await?;

    backend.admit(expired.clone()).await?;
    backend
        .dispatch(
            &expired.call_id,
            dispatch_to(&group(GROUP), later(conformance_start(), QUEUE_TTL)),
        )
        .await?;
    fixture.clock().set(later(conformance_start(), QUEUE_TTL))?;
    let claim = ClaimId::generate();
    let claimed_entries = backend
        .claim_expired(claim.clone(), ExpiryKind::Queue, 10, CLAIM_TTL)
        .await?;
    faults.duplicate(1);
    assert_eq!(
        backend
            .resolve(queue_expired(unicast_attempt(expired.call_id, 1)))
            .await?,
        Transition::Stale,
        "the retry of a queue expiry that took effect finds it stale"
    );
    faults.duplicate(1);
    backend
        .ack_expired(ExpiryKind::Queue, &claim, &ids(&claimed_entries))
        .await?;
    assert_eq!(
        record_of(backend, &expired.call_id).await?.outcome,
        Some(call_outcome(
            expired.call_id,
            OutcomeCode::NoResponders,
            Executed::No,
            1
        )),
        "the queue expiry ended the call once"
    );

    backend.admit(cancelled.clone()).await?;
    faults.duplicate(1);
    let cancel = backend
        .cancel(CallSelector::CallId(cancelled.call_id), cancel_request())
        .await?;
    assert!(
        matches!(cancel, CancelResult::Finished { call_id, outcome, .. } if call_id == cancelled.call_id && outcome == call_outcome(cancelled.call_id, OutcomeCode::Cancelled, Executed::No, 0)),
        "a duplicated cancel returns the outcome of the first"
    );

    fixture.clock().set(later(
        later(conformance_start(), QUEUE_TTL),
        super::samples::RESULT_RETENTION,
    ))?;
    faults.duplicate(1);
    assert_eq!(
        backend.sweep(SweepKind::Calls, 10).await?,
        0,
        "the retry of a sweep finds nothing more to remove"
    );
    assert_eq!(
        backend.sweep(SweepKind::Calls, 10).await?,
        0,
        "the first execution of the duplicated sweep removed every expired call"
    );
    Ok(())
}
