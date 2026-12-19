use ostrel_gateway_proto::identifiers::NodeId;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, OutcomeCode};

use super::samples::new_call;
use super::samples::{claim_request, group, nobody, op, registration, session};
use super::scenarios::{GROUP, call_outcome, ok_result, queued_call, record_of, run};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::Backend;
use crate::types::{CallState, Claimed, Completion, Deregistration, Next};

pub async fn f470_an_attempt_in_flight_of_a_registration_that_was_deregistered_still_completes_its_call<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        new_call(&op("acme.orders.v1.Orders/Create"), conformance_start()),
    )
    .await?;

    let removed = backend.deregister(&running.responder.reg_id).await?;
    let completion = backend
        .complete(&running.attempt(), ok_result("order 42"), Next::Final)
        .await?;
    let record = record_of(backend, &running.call_id()).await?;

    assert_eq!(
        removed,
        Deregistration::Removed,
        "the registration was live and is removed"
    );
    assert!(
        matches!(completion, Completion::Accepted { is_final: true, .. }),
        "the result of an attempt whose registration was removed is accepted as the final one: {completion:?}"
    );
    assert_eq!(record.state, CallState::Completed);
    assert_eq!(
        record.outcome,
        Some(call_outcome(
            running.call_id(),
            OutcomeCode::Ok,
            Executed::Yes,
            1
        )),
        "the call ends with the result the attempt gave, not as a lost responder"
    );
    assert_eq!(
        backend.members(&running.call.op, &nobody()).await?,
        Vec::new(),
        "the removed registration is no member of its op"
    );
    Ok(())
}

pub async fn f471_a_registration_that_was_deregistered_claims_nothing_and_the_queued_call_goes_to_a_live_one<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = op("acme.orders.v1.Orders/Create");
    let removed = registration(
        &session("removed"),
        NodeId::generate(),
        &group(GROUP),
        std::slice::from_ref(&create),
    );
    let live = registration(
        &session("live"),
        NodeId::generate(),
        &group(GROUP),
        std::slice::from_ref(&create),
    );
    backend.register(removed.clone()).await?;
    backend.register(live.clone()).await?;
    let first = queued_call(backend, &create, GROUP).await?;
    let second = queued_call(backend, &create, GROUP).await?;
    backend.deregister(&removed.reg_id).await?;

    let by_the_removed = backend
        .claim_invocations(claim_request(&removed, "claim-removed", 1))
        .await?;
    let by_the_removed_for_many = backend
        .claim_invocations(claim_request(&removed, "claim-removed-for-many", 64))
        .await?;
    let by_the_live = backend
        .claim_invocations(claim_request(&live, "claim-live", 2))
        .await?;

    assert_eq!(
        by_the_removed,
        Claimed::default(),
        "a registration that was removed takes no invocation"
    );
    assert_eq!(
        by_the_removed_for_many,
        Claimed::default(),
        "a registration that was removed takes no invocation however many its claim says it can take"
    );
    assert_eq!(
        by_the_live
            .invocations
            .iter()
            .map(|invocation| invocation.attempt_ref.call_id)
            .collect::<Vec<_>>(),
        vec![first.call_id, second.call_id],
        "the calls the removed registration did not take are still queued and a live registration takes them, oldest first"
    );
    Ok(())
}
