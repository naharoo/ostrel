use std::collections::BTreeMap;
use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode;

use super::broadcast::broadcast_to;
use super::group_concurrency::{amend, place, queued_in, queued_unassigned};
use super::retrying::{by_id, cancel_request, create, lost, register_responder};
use super::samples::{
    ATTEMPT_LEASE_TTL, CAPACITY, LEASE_TTL, claim_request, dispatch_to, group, later, new_call,
    nobody, node, registration, session, unicast_attempt,
};
use super::scenarios::{GROUP, decided, ok_result, queue, run};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::Backend;
use crate::types::{
    ClusterCounts, CollectRule, Next, QueueGroup, RegRenewal, Registration, Resolve, ResolveReason,
    ResolveTarget, SweepKind, Transition,
};

const MICRO: Duration = Duration::from_micros(1);

async fn counts<B: Backend>(backend: &FaultyBackend<B>) -> Result<ClusterCounts, ConformanceError> {
    Ok(backend.cluster_counts().await?)
}

fn in_flight(entries: &[(&OpId, u64)]) -> BTreeMap<OpId, u64> {
    entries
        .iter()
        .map(|(op, count)| ((*op).clone(), *count))
        .collect()
}

fn queued(entries: &[(&OpId, QueueGroup, u64)]) -> BTreeMap<(OpId, QueueGroup), u64> {
    entries
        .iter()
        .map(|(op, queue, count)| (((*op).clone(), queue.clone()), *count))
        .collect()
}

fn queue_of(name: &str) -> QueueGroup {
    QueueGroup::Group(group(name))
}

fn per_group(entries: &[(&OpId, &str, u64)]) -> BTreeMap<(OpId, GroupName), u64> {
    entries
        .iter()
        .map(|(op, name, count)| (((*op).clone(), group(name)), *count))
        .collect()
}

fn renewal(registration: &Registration, advertised_credits: u32) -> RegRenewal {
    RegRenewal {
        reg_id: registration.reg_id,
        advertised_credits,
    }
}

fn resolved_at_deadline(call_id: ostrel_gateway_proto::identifiers::CallId) -> Resolve {
    Resolve {
        reason: ResolveReason::Deadline,
        target: ResolveTarget::Call(call_id),
        next: Next::Final,
    }
}

pub async fn f394_the_counts_of_a_backend_that_holds_nothing_are_empty<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;

    assert_eq!(counts(fixture.backend()).await?, ClusterCounts::default());
    Ok(())
}

pub async fn f395_a_call_is_in_flight_from_its_admission_until_every_way_it_can_end<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (create, place) = (create(), place());
    let flight = || async { Ok::<_, ConformanceError>(counts(backend).await?.calls_in_flight) };

    let first = new_call(&create, conformance_start());
    backend.admit(first.clone()).await?;
    backend.admit(first.clone()).await?;
    assert_eq!(
        flight().await?,
        in_flight(&[(&create, 1)]),
        "an admitted call is in flight, once however often its admission is sent"
    );

    let second = new_call(&create, conformance_start());
    let third = new_call(&place, conformance_start());
    backend.admit(second.clone()).await?;
    backend.admit(third.clone()).await?;
    assert_eq!(
        flight().await?,
        in_flight(&[(&create, 2), (&place, 1)]),
        "calls are counted by their op"
    );

    queue(backend, &first).await?;
    assert_eq!(
        flight().await?,
        in_flight(&[(&create, 2), (&place, 1)]),
        "a dispatch changes nothing"
    );

    backend
        .cancel(by_id(second.call_id), cancel_request())
        .await?;
    assert_eq!(
        flight().await?,
        in_flight(&[(&create, 1), (&place, 1)]),
        "a cancel of a call nobody claimed ends it at once"
    );

    fixture.clock().set(third.deadline())?;
    backend.resolve(resolved_at_deadline(third.call_id)).await?;
    assert_eq!(
        flight().await?,
        in_flight(&[(&create, 1)]),
        "the deadline ends an admitted call"
    );
    Ok(())
}

pub async fn f396_a_call_whose_attempt_runs_stays_in_flight_until_its_result_or_the_loss_of_its_lease<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (create, place) = (create(), place());

    let completing = run(&fixture, new_call(&create, conformance_start())).await?;
    let cancelled = run(&fixture, new_call(&place, conformance_start())).await?;
    let lost_lease = run(&fixture, new_call(&amend(), conformance_start())).await?;
    let amend = amend();
    assert_eq!(
        counts(backend).await?.calls_in_flight,
        in_flight(&[(&amend, 1), (&create, 1), (&place, 1)]),
        "a claimed call is in flight"
    );

    backend
        .cancel(by_id(cancelled.call_id()), cancel_request())
        .await?;
    assert_eq!(
        counts(backend).await?.calls_in_flight,
        in_flight(&[(&amend, 1), (&create, 1), (&place, 1)]),
        "a cancel of a running call asks its attempt to stop and the call stays in flight until it has"
    );

    backend
        .complete(&completing.attempt(), ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        counts(backend).await?.calls_in_flight,
        in_flight(&[(&amend, 1), (&place, 1)]),
        "a final result ends the call"
    );
    backend
        .complete(&cancelled.attempt(), ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        counts(backend).await?.calls_in_flight,
        in_flight(&[(&amend, 1)]),
        "the result of the attempt a cancel stopped ends its call"
    );

    assert_eq!(
        backend
            .resolve(lost(&lost_lease.attempt(), Next::Final))
            .await?,
        Transition::Stale,
        "the loss of a lease is stale while the lease lasts"
    );
    fixture.clock().advance(ATTEMPT_LEASE_TTL)?;
    backend
        .resolve(lost(&lost_lease.attempt(), Next::Final))
        .await?;
    assert_eq!(
        counts(backend).await?.calls_in_flight,
        BTreeMap::new(),
        "the loss of an attempt's lease ends its call"
    );
    Ok(())
}

pub async fn f397_a_queue_holds_an_invocation_from_its_dispatch_until_a_claim_a_cancel_the_deadline_or_its_queue_expiry<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = create();
    let depth = || async { Ok::<_, ConformanceError>(counts(backend).await?.queue_depth) };

    let admitted = new_call(&create, conformance_start());
    backend.admit(admitted.clone()).await?;
    assert_eq!(
        depth().await?,
        BTreeMap::new(),
        "a call nobody dispatched holds no queue"
    );

    let claimed = new_call(&create, conformance_start());
    let cancelled = new_call(&create, conformance_start());
    let elsewhere = new_call(&create, conformance_start());
    let unassigned = new_call(&create, conformance_start());
    let expiring = new_call(&create, conformance_start());
    queue(backend, &claimed).await?;
    queue(backend, &cancelled).await?;
    queued_in(backend, &elsewhere, "other").await?;
    queued_unassigned(backend, &unassigned, None).await?;
    let queue_ends = later(conformance_start(), Duration::from_secs(10));
    backend.admit(expiring.clone()).await?;
    backend
        .dispatch(&expiring.call_id, dispatch_to(&group(GROUP), queue_ends))
        .await?;
    assert_eq!(
        depth().await?,
        queued(&[
            (&create, queue_of(GROUP), 3),
            (&create, queue_of("other"), 1),
            (&create, QueueGroup::Unassigned, 1),
        ]),
        "each queue counts its invocations, the unassigned queue apart"
    );

    let responder = register_responder(backend, "responder-session", &claimed).await?;
    backend
        .claim_invocations(claim_request(&responder, "claim-of-the-oldest", 1))
        .await?;
    assert_eq!(
        depth().await?,
        queued(&[
            (&create, queue_of(GROUP), 2),
            (&create, queue_of("other"), 1),
            (&create, QueueGroup::Unassigned, 1),
        ]),
        "a claim takes an invocation out of its queue"
    );

    backend
        .cancel(by_id(cancelled.call_id), cancel_request())
        .await?;
    assert_eq!(
        depth().await?,
        queued(&[
            (&create, queue_of(GROUP), 1),
            (&create, queue_of("other"), 1),
            (&create, QueueGroup::Unassigned, 1),
        ]),
        "a cancel deletes the invocation of a call nobody claimed"
    );

    fixture.clock().set(queue_ends)?;
    backend
        .resolve(Resolve {
            reason: ResolveReason::QueueExpired {
                outcome: decided(OutcomeCode::NoResponders, ""),
            },
            target: ResolveTarget::Attempt(unicast_attempt(expiring.call_id, 1)),
            next: Next::Final,
        })
        .await?;
    assert_eq!(
        depth().await?,
        queued(&[
            (&create, queue_of("other"), 1),
            (&create, QueueGroup::Unassigned, 1),
        ]),
        "a queue expiry that ends the call deletes its invocation, and an emptied queue has no entry"
    );

    fixture.clock().set(elsewhere.deadline())?;
    for call in [&elsewhere, &unassigned] {
        backend.resolve(resolved_at_deadline(call.call_id)).await?;
    }
    assert_eq!(
        depth().await?,
        BTreeMap::new(),
        "the deadline deletes the invocation of a call nobody claimed"
    );
    Ok(())
}

pub async fn f398_a_registration_counts_for_each_op_it_serves_until_it_ends_or_its_lease_has_passed<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (create, place) = (create(), place());
    let (s1, s2, s3) = (session("s1"), session("s2"), session("s3"));
    let both = registration(
        &s1,
        node("1.0.0").node_id,
        &group("blue"),
        &[create.clone(), place.clone()],
    );
    let twin = registration(
        &s2,
        node("1.0.0").node_id,
        &group("blue"),
        std::slice::from_ref(&create),
    );
    let green = registration(
        &s3,
        node("1.0.0").node_id,
        &group("green"),
        std::slice::from_ref(&create),
    );
    let cap = u64::from(CAPACITY);

    backend.register(both.clone()).await?;
    let one = counts(backend).await?;
    assert_eq!(
        one.registrations,
        per_group(&[(&create, "blue", 1), (&place, "blue", 1)]),
        "a registration counts for each op it serves"
    );
    assert_eq!(
        one.free_credits,
        per_group(&[(&create, "blue", cap), (&place, "blue", cap)]),
        "a new registration advertises its whole capacity"
    );

    backend.register(both.clone()).await?;
    backend.register(twin.clone()).await?;
    backend.register(green.clone()).await?;
    let all = counts(backend).await?;
    assert_eq!(
        all.registrations,
        per_group(&[
            (&create, "blue", 2),
            (&create, "green", 1),
            (&place, "blue", 1),
        ]),
        "registering again by reg id adds nothing; groups and ops are counted apart"
    );
    assert_eq!(
        all.free_credits,
        per_group(&[
            (&create, "blue", 2 * cap),
            (&create, "green", cap),
            (&place, "blue", cap),
        ])
    );

    backend.renew(&s1, &[renewal(&both, 1)]).await?;
    backend.renew(&s2, &[renewal(&twin, 3)]).await?;
    backend.renew(&s3, &[renewal(&green, 0)]).await?;
    let renewed = counts(backend).await?;
    assert_eq!(
        renewed.free_credits,
        per_group(&[
            (&create, "blue", 4),
            (&create, "green", 0),
            (&place, "blue", 1)
        ]),
        "the credits are what each live registration last advertised, a group at zero keeps its entry"
    );
    assert_eq!(
        renewed.registrations, all.registrations,
        "a renewal changes no registration count"
    );

    backend.deregister(&twin.reg_id).await?;
    backend.deregister(&twin.reg_id).await?;
    let after = counts(backend).await?;
    assert_eq!(
        after.registrations,
        per_group(&[
            (&create, "blue", 1),
            (&create, "green", 1),
            (&place, "blue", 1),
        ]),
        "a deregistration removes the registration"
    );
    assert_eq!(
        after.free_credits,
        per_group(&[
            (&create, "blue", 1),
            (&create, "green", 0),
            (&place, "blue", 1)
        ])
    );
    Ok(())
}

pub async fn f399_a_registration_whose_lease_has_passed_is_not_counted_with_or_without_a_sweep<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = create();
    let (s1, s2) = (session("s1"), session("s2"));
    let early = registration(
        &s1,
        node("1.0.0").node_id,
        &group("blue"),
        std::slice::from_ref(&create),
    );
    let late = registration(
        &s2,
        node("1.0.0").node_id,
        &group("blue"),
        std::slice::from_ref(&create),
    );
    backend.register(early.clone()).await?;
    fixture.clock().advance(Duration::from_secs(10))?;
    backend.register(late.clone()).await?;
    let cap = u64::from(CAPACITY);

    let ten_seconds = Duration::from_secs(10);
    fixture
        .clock()
        .advance(LEASE_TTL.saturating_sub(ten_seconds).saturating_sub(MICRO))?;
    let before = counts(backend).await?;
    assert_eq!(
        before.registrations,
        per_group(&[(&create, "blue", 2)]),
        "a microsecond before its lease ends a registration is counted"
    );

    fixture.clock().advance(MICRO)?;
    let ended = counts(backend).await?;
    assert_eq!(
        ended.registrations,
        per_group(&[(&create, "blue", 1)]),
        "at the instant its lease has passed a registration is not counted, and no sweep ran"
    );
    assert_eq!(
        ended.free_credits,
        per_group(&[(&create, "blue", cap)]),
        "nor are its credits"
    );

    backend.sweep(SweepKind::Registrations, 10).await?;
    assert_eq!(
        counts(backend).await?,
        ended,
        "a sweep that deletes the registration changes nothing"
    );

    backend.renew(&s2, &[renewal(&late, 2)]).await?;
    fixture.clock().advance(LEASE_TTL)?;
    assert_eq!(
        counts(backend).await?,
        ClusterCounts::default(),
        "a group whose last registration lapsed has no entry"
    );

    backend.register(early).await?;
    assert_eq!(
        counts(backend).await?.registrations,
        per_group(&[(&create, "blue", 1)]),
        "a registration that lapsed counts again once it registers again"
    );
    Ok(())
}

pub async fn f400_a_broadcast_is_one_call_in_flight_and_one_invocation_in_the_queue_of_each_branch<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let alerts = super::broadcast::alerts();
    let call = super::broadcast::broadcast_call(conformance_start());
    let blue = registration(
        &session("blue-session"),
        node("1.0.0").node_id,
        &group("blue"),
        std::slice::from_ref(&alerts),
    );
    let green = registration(
        &session("green-session"),
        node("1.0.0").node_id,
        &group("green"),
        std::slice::from_ref(&alerts),
    );
    backend.register(blue.clone()).await?;
    backend.register(green.clone()).await?;
    backend.admit(call.clone()).await?;
    backend
        .dispatch(
            &call.call_id,
            broadcast_to(&["blue", "green"], Some(CollectRule::All), call.deadline()),
        )
        .await?;
    let started = counts(backend).await?;
    assert_eq!(
        started.calls_in_flight,
        in_flight(&[(&alerts, 1)]),
        "a Broadcast is one call in flight however many branches it has"
    );
    assert_eq!(
        started.queue_depth,
        queued(&[
            (&alerts, queue_of("blue"), 1),
            (&alerts, queue_of("green"), 1)
        ]),
        "each branch holds one invocation in the queue of its group"
    );
    assert_eq!(
        started.registrations,
        per_group(&[(&alerts, "blue", 1), (&alerts, "green", 1)])
    );

    backend
        .claim_invocations(claim_request(&blue, "blue-claim", 1))
        .await?;
    let claimed = counts(backend).await?;
    assert_eq!(
        claimed.queue_depth,
        queued(&[(&alerts, queue_of("green"), 1)]),
        "the branch a responder claimed is out of its queue and the other still waits"
    );
    assert_eq!(claimed.calls_in_flight, in_flight(&[(&alerts, 1)]));
    let advertised = u64::from(CAPACITY);
    assert_eq!(
        started.free_credits,
        per_group(&[
            (&alerts, "blue", advertised),
            (&alerts, "green", advertised)
        ]),
        "a registration's credits are what it last advertised, whatever calls are in flight and until a claim uses them"
    );
    assert_eq!(
        claimed.free_credits,
        per_group(&[
            (&alerts, "blue", advertised - 1),
            (&alerts, "green", advertised)
        ]),
        "a claim uses one of the credits of the registration that made it and of no other"
    );

    let branch = |name: &str| ostrel_gateway_proto::identifiers::AttemptRef {
        call_id: call.call_id,
        branch: ostrel_gateway_proto::identifiers::Branch::Group(group(name)),
        attempt: super::retrying::number(1),
    };
    backend
        .complete(&branch("blue"), ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        counts(backend).await?.calls_in_flight,
        in_flight(&[(&alerts, 1)]),
        "the call stays in flight while a branch is undecided"
    );

    backend
        .claim_invocations(claim_request(&green, "green-claim", 1))
        .await?;
    backend
        .complete(&branch("green"), ok_result("done"), Next::Final)
        .await?;
    let ended = counts(backend).await?;
    assert_eq!(
        ended.calls_in_flight,
        BTreeMap::new(),
        "the last branch to end ends the call"
    );
    assert_eq!(ended.queue_depth, BTreeMap::new());
    Ok(())
}

pub async fn f401_a_reselection_moves_the_count_of_its_invocation_to_the_queue_it_lands_in<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = create();
    let (call, _registrations) =
        super::reselection::queued_for(backend, "alpha", &["alpha", "beta"]).await?;
    assert_eq!(
        counts(backend).await?.queue_depth,
        queued(&[(&create, queue_of("alpha"), 1)]),
        "the invocation waits in the group it was dispatched to"
    );

    fixture.clock().set(super::reselection::first_expiry())?;
    backend
        .resolve(super::reselection::reselect(
            super::reselection::first_attempt(call.call_id),
            "beta",
            later(super::reselection::first_expiry(), Duration::from_secs(10)),
        ))
        .await?;
    let reselected = counts(backend).await?;
    assert_eq!(
        reselected.queue_depth,
        queued(&[(&create, queue_of("beta"), 1)]),
        "the whole invocation moved: the queue it left is empty and the one it reached counts it"
    );
    assert_eq!(
        reselected.calls_in_flight,
        in_flight(&[(&create, 1)]),
        "a reselection ends nothing"
    );
    Ok(())
}

pub async fn f402_a_retry_and_a_redelivery_keep_the_call_in_flight_and_queue_the_next_attempt<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let (create, place) = (create(), place());

    let retried = run(&fixture, new_call(&create, conformance_start())).await?;
    let redelivered = run(&fixture, new_call(&place, conformance_start())).await?;
    fixture.clock().advance(ATTEMPT_LEASE_TTL)?;
    let due = later(
        conformance_start(),
        ATTEMPT_LEASE_TTL + Duration::from_secs(1),
    );
    backend
        .resolve(lost(&retried.attempt(), Next::RetryAt(due)))
        .await?;
    let after_retry = counts(backend).await?;
    assert_eq!(
        after_retry.calls_in_flight,
        in_flight(&[(&create, 1), (&place, 1)]),
        "a call waiting for its retry is in flight"
    );
    assert_eq!(
        after_retry.queue_depth,
        BTreeMap::new(),
        "and holds no invocation until its retry is dispatched"
    );

    backend
        .resolve(lost(
            &redelivered.attempt(),
            super::samples::redelivery_until(later(due, Duration::from_secs(10))),
        ))
        .await?;
    assert_eq!(
        counts(backend).await?.queue_depth,
        queued(&[(&place, queue_of(GROUP), 1)]),
        "a redelivery queues the next attempt at once, in the same group"
    );

    fixture.clock().set(due)?;
    let dispatched = backend
        .dispatch(
            &retried.call_id(),
            super::retrying::dispatch_attempt(2, retried.call.deadline()),
        )
        .await?;
    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "the retry dispatches its second attempt once it is due: {dispatched:?}"
    );
    let queued_again = counts(backend).await?;
    assert_eq!(
        queued_again.queue_depth,
        queued(&[(&create, queue_of(GROUP), 1), (&place, queue_of(GROUP), 1)]),
        "the retry's attempt joins the queue when it is dispatched"
    );
    assert_eq!(
        queued_again.calls_in_flight,
        in_flight(&[(&create, 1), (&place, 1)]),
        "neither the retry nor the redelivery changed the calls in flight"
    );
    Ok(())
}

pub async fn f403_a_broadcast_whose_collect_policy_is_satisfied_ends_and_empties_the_queues_of_its_other_branches<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let alerts = super::broadcast::alerts();
    let call = super::broadcast::broadcast_call(conformance_start());
    let blue = registration(
        &session("blue-session"),
        node("1.0.0").node_id,
        &group("blue"),
        std::slice::from_ref(&alerts),
    );
    let green = registration(
        &session("green-session"),
        node("1.0.0").node_id,
        &group("green"),
        std::slice::from_ref(&alerts),
    );
    backend.register(blue.clone()).await?;
    backend.register(green).await?;
    backend.admit(call.clone()).await?;
    backend
        .dispatch(
            &call.call_id,
            broadcast_to(
                &["blue", "green"],
                Some(CollectRule::FirstOk),
                call.deadline(),
            ),
        )
        .await?;
    backend
        .claim_invocations(claim_request(&blue, "blue-claim", 1))
        .await?;
    assert_eq!(
        counts(backend).await?.queue_depth,
        queued(&[(&alerts, queue_of("green"), 1)]),
        "one branch runs and the other waits"
    );

    backend
        .complete(
            &ostrel_gateway_proto::identifiers::AttemptRef {
                call_id: call.call_id,
                branch: ostrel_gateway_proto::identifiers::Branch::Group(group("blue")),
                attempt: super::retrying::number(1),
            },
            ok_result("done"),
            Next::Final,
        )
        .await?;
    let ended = counts(backend).await?;
    assert_eq!(
        ended.calls_in_flight,
        BTreeMap::new(),
        "the first OK satisfies the Collect Policy and ends the call with a branch undecided"
    );
    assert_eq!(
        ended.queue_depth,
        BTreeMap::new(),
        "the branch nobody claimed is taken out of its queue"
    );
    Ok(())
}

pub async fn f406_a_claim_uses_the_credits_of_its_registration_and_a_renewal_sets_them_again<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let create = create();
    let first_call = new_call(&create, conformance_start());
    queue(backend, &first_call).await?;
    for _ in 0..5 {
        queue(backend, &new_call(&create, conformance_start())).await?;
    }
    let responder = register_responder(backend, "responder-session", &first_call).await?;
    let free = || async { Ok::<_, ConformanceError>(counts(backend).await?.free_credits) };
    let credits = |free: u64| per_group(&[(&create, GROUP, free)]);
    let advertised_to_dispatch = || async {
        let members = backend.members(&create, &nobody()).await?;
        Ok::<_, ConformanceError>(
            members
                .iter()
                .map(|info| info.advertised_credits)
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(
        free().await?,
        credits(u64::from(CAPACITY)),
        "a registration has its capacity before it claims"
    );

    let first = claim_request(&responder, "first-claim", 2);
    assert_eq!(
        backend
            .claim_invocations(first.clone())
            .await?
            .invocations
            .len(),
        2
    );
    assert_eq!(
        free().await?,
        credits(u64::from(CAPACITY) - 2),
        "each invocation a claim takes uses a credit"
    );
    assert_eq!(
        advertised_to_dispatch().await?,
        vec![u64::from(CAPACITY)],
        "what dispatch reads is what the registration last advertised, whatever it has claimed since"
    );

    assert_eq!(backend.claim_invocations(first).await?.invocations.len(), 2);
    assert_eq!(
        free().await?,
        credits(u64::from(CAPACITY) - 2),
        "the replay of a claim uses no credit again"
    );

    backend
        .claim_invocations(claim_request(&responder, "second-claim", 1))
        .await?;
    assert_eq!(free().await?, credits(u64::from(CAPACITY) - 3));

    backend
        .renew(&responder.session_id, &[renewal(&responder, 2)])
        .await?;
    assert_eq!(
        free().await?,
        credits(2),
        "a renewal sets the credits the registration has, whatever it claimed before"
    );

    assert_eq!(
        backend
            .claim_invocations(claim_request(&responder, "third-claim", 3))
            .await?
            .invocations
            .len(),
        3
    );
    assert_eq!(
        free().await?,
        credits(0),
        "a claim of more invocations than the credits left leaves none, not a negative number"
    );

    backend
        .renew(&responder.session_id, &[renewal(&responder, 4)])
        .await?;
    assert_eq!(free().await?, credits(4));
    assert_eq!(
        backend
            .claim_invocations(claim_request(&responder, "fourth-claim", 4))
            .await?
            .invocations
            .len(),
        0
    );
    assert_eq!(
        free().await?,
        credits(4),
        "a claim that takes nothing uses nothing"
    );
    Ok(())
}
