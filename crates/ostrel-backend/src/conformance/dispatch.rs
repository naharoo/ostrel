use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{AttemptNumber, Branch, CallId};
use ostrel_values::NodeId;

use super::events::next_event;
use super::samples::{
    DISPATCH_GRACE, attempt_span_id, branches_to, claim_request, dispatch_to, earlier, group,
    later, new_call, op, registration, session, subjects, unicast_attempt,
};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::types::{
    CallState, Channel, ClaimId, Claimed, CollectRule, DispatchSpec, Event, ExpiryKind,
    ExpirySubject, QueueGroup, Target, Transition,
};
use crate::{Backend, BackendError};

const CLAIM_TTL: Duration = Duration::from_secs(30);
const QUEUE_TTL: Duration = Duration::from_secs(5);

pub async fn f25_dispatch_queues_the_call_and_publishes_enqueued<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let default = group("default");
    let call = new_call(&create, conformance_start());
    backend.admit(call.clone()).await?;
    let mut queue_events = backend
        .subscribe(&[Channel::Queue {
            op: create.clone(),
            group: QueueGroup::Group(default.clone()),
        }])
        .await?;
    let mut call_events = backend.subscribe(&[Channel::Call(call.call_id)]).await?;

    let dispatched = backend
        .dispatch(
            &call.call_id,
            dispatch_to(&default, later(conformance_start(), QUEUE_TTL)),
        )
        .await?;

    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "an admitted call is dispatched"
    );
    let record = backend.call(&call.call_id).await?;
    assert_eq!(
        record.as_ref().map(|record| record.state),
        Some(CallState::Queued),
        "the call is QUEUED"
    );
    assert_eq!(
        record.as_ref().map(|record| record
            .branches
            .iter()
            .map(|branch| (branch.branch.clone(), branch.state, branch.current_attempt))
            .collect::<Vec<_>>()),
        Some(vec![(
            Branch::Unicast,
            CallState::Queued,
            AttemptNumber::FIRST
        )]),
        "its branch is QUEUED with the dispatched attempt as its current attempt"
    );
    assert_eq!(
        next_event(&mut queue_events).await?,
        Event::Enqueued {
            op: create,
            group: QueueGroup::Group(default),
        },
        "the group's queue channel learns of the invocation"
    );
    assert_eq!(
        next_event(&mut call_events).await?,
        Event::CallChanged {
            call_id: call.call_id,
            state: CallState::Queued,
        },
        "the call's channel learns that it is queued"
    );

    fixture
        .clock()
        .set(later(conformance_start(), DISPATCH_GRACE))?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::Dispatch, 10, CLAIM_TTL)
                .await?
        ),
        Vec::new(),
        "dispatching removed the Dispatch watchdog"
    );
    Ok(())
}

pub async fn f31_an_unclaimed_invocation_expires_into_a_claimable_queue_entry<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let default = group("default");
    let call = new_call(&create, conformance_start());
    let queue_expires_at = later(conformance_start(), QUEUE_TTL);
    backend.admit(call.clone()).await?;
    backend
        .dispatch(&call.call_id, dispatch_to(&default, queue_expires_at))
        .await?;

    fixture
        .clock()
        .set(earlier(queue_expires_at, Duration::from_micros(1)))?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::Queue, 10, CLAIM_TTL)
                .await?
        ),
        Vec::new(),
        "the Queue entry is not due before the queue expiry"
    );

    fixture.clock().set(queue_expires_at)?;
    assert_eq!(
        subjects(
            &backend
                .claim_expired(ClaimId::generate(), ExpiryKind::Queue, 10, CLAIM_TTL)
                .await?
        ),
        vec![(
            ExpiryKind::Queue,
            ExpirySubject::Attempt(unicast_attempt(call.call_id, 1))
        )],
        "the Queue entry of the unclaimed invocation is due at its queue expiry"
    );
    let responder = registration(
        &session("s1"),
        NodeId::generate(),
        &default,
        std::slice::from_ref(&create),
    );
    backend.register(responder.clone()).await?;
    assert_eq!(
        backend
            .claim_invocations(claim_request(&responder, "claim-1", 10))
            .await?,
        Claimed::default(),
        "an invocation whose queue expiry has passed is not claimable"
    );
    assert_eq!(
        backend
            .call(&call.call_id)
            .await?
            .map(|record| record.state),
        Some(CallState::Queued),
        "the call stays QUEUED until the Queue reaper resolves the expiry"
    );
    Ok(())
}

pub async fn f116_dispatch_is_precondition_checked_and_rejects_targets_the_call_cannot_take<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let default = group("default");
    let call = new_call(&create, conformance_start());
    let to_default = dispatch_to(&default, call.deadline());
    backend.admit(call.clone()).await?;

    assert_eq!(
        backend
            .dispatch(&CallId::generate(), to_default.clone())
            .await?,
        Transition::Stale,
        "a call that does not exist is stale"
    );

    let invalid = [
        (
            "a Broadcast target for a unicast call",
            DispatchSpec {
                target: Target::Broadcast {
                    branches: branches_to(vec![default.clone()]),
                },
                ..to_default.clone()
            },
        ),
        (
            "a Broadcast branch of a unicast call",
            DispatchSpec {
                target: Target::Group {
                    span_id: attempt_span_id(),
                    branch: Branch::Group(default.clone()),
                    group: default.clone(),
                },
                ..to_default.clone()
            },
        ),
        (
            "a Collect Policy for a unicast call",
            DispatchSpec {
                collect: Some(CollectRule::All),
                ..to_default.clone()
            },
        ),
    ];
    for (what, spec) in invalid {
        let rejected = backend.dispatch(&call.call_id, spec).await;
        assert!(
            matches!(rejected, Err(BackendError::Invalid { .. })),
            "{what} is invalid: {rejected:?}"
        );
    }
    assert_eq!(
        backend
            .call(&call.call_id)
            .await?
            .map(|record| record.state),
        Some(CallState::Admitted),
        "a rejected dispatch leaves the call ADMITTED"
    );

    assert!(
        matches!(
            backend.dispatch(&call.call_id, to_default.clone()).await?,
            Transition::Applied(_)
        ),
        "the admitted call is dispatched"
    );
    assert_eq!(
        backend.dispatch(&call.call_id, to_default).await?,
        Transition::Stale,
        "a QUEUED call is not dispatched again"
    );
    let responder = registration(
        &session("s1"),
        NodeId::generate(),
        &default,
        std::slice::from_ref(&create),
    );
    backend.register(responder.clone()).await?;
    assert_eq!(
        backend
            .claim_invocations(claim_request(&responder, "claim-1", 10))
            .await?
            .invocations
            .len(),
        1,
        "the stale dispatch enqueued nothing"
    );
    Ok(())
}
