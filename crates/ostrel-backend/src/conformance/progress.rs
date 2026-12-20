use std::time::Duration;

use ostrel_gateway_proto::identifiers::{AttemptRef, CallId};
use ostrel_gateway_proto::ostrel::gateway::v1::Progress;
use ostrel_values::{NodeId, Ts};

use super::FaultyBackend;
use super::event_stream::assert_silent;
use super::events::next_event;
use super::samples::{
    ATTEMPT_LEASE_TTL, earlier, later, new_call, op, report_id, session, stamped, unicast_attempt,
};
use super::scenarios::{call_with_timers, entries_due_for, ok_result, record_of, run};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::types::{
    AttemptProgress, AttemptResult, AttemptState, CallSelector, CallState, CancelRequest, Channel,
    ClaimId, Event, ExpiryKind, ExpirySubject, Next, Registration, ReportedProgress, Resolve,
    ResolveReason, ResolveTarget, SessionId, Transition,
};
use crate::{Backend, BackendError};

const ONE_MICROSECOND: Duration = Duration::from_micros(1);

pub(super) fn heartbeat(
    attempt: &AttemptRef,
    session_text: &str,
    node_id: NodeId,
) -> AttemptProgress {
    AttemptProgress {
        attempt_ref: attempt.clone(),
        session_id: session(session_text),
        node_id,
        lease_ttl: ATTEMPT_LEASE_TTL,
        progress: None,
    }
}

/// A heartbeat from the Session the call's responder registered on.
pub(super) fn claimed_on(attempt: &AttemptRef, node_id: NodeId) -> AttemptProgress {
    heartbeat(attempt, "responder-session", node_id)
}

pub(super) fn report(heartbeat: AttemptProgress, percent: u32) -> AttemptProgress {
    report_numbered(heartbeat, percent, u64::from(percent) + 1)
}

/// A report of `percent` that the node drew `number` for.
pub(super) fn report_numbered(
    heartbeat: AttemptProgress,
    percent: u32,
    number: u64,
) -> AttemptProgress {
    AttemptProgress {
        progress: Some(ReportedProgress {
            id: report_id(number),
            progress: Progress {
                percent: Some(percent),
                message: format!("{percent}% done"),
                at: None,
            },
        }),
        ..heartbeat
    }
}

fn lost(attempt: &AttemptRef) -> Resolve {
    Resolve {
        reason: ResolveReason::AttemptLost,
        target: ResolveTarget::Attempt(attempt.clone()),
        next: Next::Final,
    }
}

fn cancel_request() -> CancelRequest {
    CancelRequest {
        reason: "caller gave up".to_owned(),
        by: "client-a".to_owned(),
    }
}

pub async fn f43_progress_renews_the_attempt_lease_and_rehomes_the_attempt<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        new_call(&op("acme.orders.v1.Orders/Create"), conformance_start()),
    )
    .await?;
    let attempt = running.attempt();
    let first_lease_end = running.invocation.lease_expires_at;
    let resumed_on = NodeId::generate();
    resume_registration(backend, &running.responder, "resumed-session", resumed_on).await?;
    let renewed_at = fixture.clock().advance(Duration::from_secs(10))?;

    let states = backend
        .progress(&[
            heartbeat(&attempt, "resumed-session", resumed_on),
            heartbeat(&unicast_attempt(CallId::generate(), 1), "s9", resumed_on),
        ])
        .await?;

    let renewed_lease_end = later(renewed_at, ATTEMPT_LEASE_TTL);
    assert_eq!(
        states,
        vec![AttemptState::Running, AttemptState::Gone],
        "one state per entry, in order"
    );
    assert_eq!(
        record_of(backend, &running.call_id())
            .await?
            .branches
            .iter()
            .flat_map(|branch| branch.attempts.iter().map(|attempt| (
                attempt.session_id.clone(),
                attempt.node_id,
                attempt.lease_expires_at,
                attempt.claimed_at,
            )))
            .collect::<Vec<_>>(),
        vec![(
            session("resumed-session"),
            resumed_on,
            renewed_lease_end,
            conformance_start(),
        )],
        "the attempt is leased anew and moved to the reporting Session and node"
    );
    assert_eq!(
        entries_due_for(&fixture, running.call_id(), first_lease_end).await?,
        Vec::new(),
        "the old lease end is no longer due"
    );
    assert_eq!(
        backend.resolve(lost(&attempt)).await?,
        Transition::Stale,
        "the attempt is not lost at its old lease end"
    );

    let mut old_node = backend
        .subscribe(&[Channel::Node(running.responder.node_id)])
        .await?;
    let mut new_node = backend.subscribe(&[Channel::Node(resumed_on)]).await?;
    backend
        .cancel(CallSelector::CallId(running.call_id()), cancel_request())
        .await?;
    assert_eq!(
        next_event(&mut new_node).await?,
        Event::CancelAttempt {
            attempt: attempt.clone(),
            reason: "caller gave up".to_owned(),
        },
        "a cancel reaches the node the attempt moved to"
    );
    assert_silent(
        backend,
        Channel::Node(running.responder.node_id),
        &mut old_node,
        "and not the node it left",
    )
    .await?;

    assert_eq!(
        entries_due_for(
            &fixture,
            running.call_id(),
            earlier(renewed_lease_end, ONE_MICROSECOND)
        )
        .await?,
        Vec::new()
    );
    assert_eq!(
        entries_due_for(&fixture, running.call_id(), renewed_lease_end).await?,
        vec![(
            ExpiryKind::AttemptLease,
            ExpirySubject::Attempt(attempt.clone())
        )],
        "the AttemptLease entry moved to the new lease end"
    );
    Ok(())
}

pub async fn f44_progress_of_an_ended_attempt_is_gone<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let create = op("acme.orders.v1.Orders/Create");

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create, conformance_start())).await?;
    let attempt = running.attempt();
    backend
        .complete(&attempt, ok_result("done"), Next::Final)
        .await?;
    assert_eq!(
        backend
            .progress(&[claimed_on(&attempt, running.responder.node_id)])
            .await?,
        vec![AttemptState::Gone],
        "the attempt's result was accepted"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create, conformance_start())).await?;
    let attempt = running.attempt();
    fixture.clock().set(running.invocation.lease_expires_at)?;
    assert_eq!(
        backend
            .progress(&[claimed_on(&attempt, running.responder.node_id)])
            .await?,
        vec![AttemptState::Gone],
        "the attempt's lease has ended, though nothing resolved it yet"
    );
    assert!(
        matches!(
            backend.resolve(lost(&attempt)).await?,
            Transition::Applied(_)
        ),
        "the heartbeat after the lease end renewed nothing"
    );
    assert_eq!(
        backend
            .progress(&[claimed_on(&attempt, running.responder.node_id)])
            .await?,
        vec![AttemptState::Gone],
        "the attempt was lost"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, new_call(&create, conformance_start())).await?;
    let attempt = running.attempt();
    backend
        .cancel(CallSelector::CallId(running.call_id()), cancel_request())
        .await?;
    backend
        .complete(&attempt, AttemptResult::Cancelled, Next::Final)
        .await?;
    assert_eq!(
        backend
            .progress(&[
                claimed_on(&attempt, running.responder.node_id),
                heartbeat(
                    &unicast_attempt(running.call_id(), 2),
                    "responder-session",
                    running.responder.node_id
                ),
            ])
            .await?,
        vec![AttemptState::Gone, AttemptState::Gone],
        "the call is terminal, and its attempt 2 was never claimed"
    );
    Ok(())
}

pub async fn f105_only_progress_reports_rearm_the_progress_entry<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let create = op("acme.orders.v1.Orders/Create");
    let interval = Duration::from_secs(10);

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        call_with_timers(backend, &create, None, Some(10_000)).await?,
    )
    .await?;
    let attempt = running.attempt();
    fixture.clock().advance(Duration::from_secs(5))?;
    backend
        .progress(&[claimed_on(&attempt, running.responder.node_id)])
        .await?;
    assert_eq!(
        entries_due_for(
            &fixture,
            running.call_id(),
            later(conformance_start(), interval)
        )
        .await?,
        vec![(
            ExpiryKind::Progress,
            ExpirySubject::Attempt(attempt.clone())
        )],
        "an automatic heartbeat leaves the Progress entry where the claim put it"
    );

    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        call_with_timers(backend, &create, None, Some(10_000)).await?,
    )
    .await?;
    let attempt = running.attempt();
    let mut call_events = backend
        .subscribe(&[Channel::Call(running.call_id())])
        .await?;
    let reported_at = fixture.clock().advance(Duration::from_secs(5))?;
    let reported = report(claimed_on(&attempt, running.responder.node_id), 40);

    assert_eq!(
        backend.progress(std::slice::from_ref(&reported)).await?,
        vec![AttemptState::Running]
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?.progress,
        reported
            .progress
            .as_ref()
            .map(|sent| stamped(sent, reported_at)),
        "the report is recorded on the call, stamped with the Backend's time of its recording"
    );
    assert_eq!(
        next_event(&mut call_events).await?,
        Event::CallChanged {
            call_id: running.call_id(),
            state: CallState::Running,
        },
        "the report is published on the call's channel"
    );
    let missed_at = later(reported_at, interval);
    assert_eq!(
        entries_due_for(
            &fixture,
            running.call_id(),
            earlier(missed_at, ONE_MICROSECOND)
        )
        .await?,
        Vec::new(),
        "the report moved the Progress entry"
    );
    assert_eq!(
        backend
            .resolve(Resolve {
                reason: ResolveReason::ProgressMissed,
                target: ResolveTarget::Attempt(attempt.clone()),
                next: Next::Stop {
                    pending_outcome: super::scenarios::decided(
                        ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode::ResponderFailed,
                        "PROGRESS_TIMEOUT"
                    ),
                },
            })
            .await?,
        Transition::Stale,
        "no progress is missed a progress interval after the claim, as a report came since"
    );
    assert_eq!(
        entries_due_for(&fixture, running.call_id(), missed_at).await?,
        vec![(
            ExpiryKind::Progress,
            ExpirySubject::Attempt(attempt.clone())
        )],
        "the Progress entry is due a progress interval after the report"
    );
    Ok(())
}

pub async fn f123_progress_rejects_an_unusable_lease_and_never_rearms_a_stopping_attempt<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        call_with_timers(
            backend,
            &op("acme.orders.v1.Orders/Create"),
            None,
            Some(10_000),
        )
        .await?,
    )
    .await?;
    let attempt = running.attempt();
    let node_id = running.responder.node_id;
    let unchanged = record_of(backend, &running.call_id()).await?;
    fixture.clock().advance(Duration::from_secs(1))?;

    assert_eq!(
        backend.progress(&[]).await?,
        Vec::new(),
        "no entries have no states"
    );
    for (what, lease_ttl) in [
        ("a zero lease ttl", Duration::ZERO),
        (
            "a lease ttl finer than a microsecond",
            Duration::from_nanos(1),
        ),
    ] {
        let rejected = backend
            .progress(&[
                claimed_on(&attempt, node_id),
                AttemptProgress {
                    lease_ttl,
                    ..claimed_on(&attempt, node_id)
                },
            ])
            .await;
        assert!(
            matches!(rejected, Err(BackendError::Invalid { .. })),
            "{what} is invalid: {rejected:?}"
        );
    }
    assert_eq!(
        record_of(backend, &running.call_id()).await?,
        unchanged,
        "an invalid entry renews nothing, not even the valid entries before it"
    );

    backend
        .cancel(CallSelector::CallId(running.call_id()), cancel_request())
        .await?;
    let reported_at = fixture.clock().advance(Duration::from_secs(1))?;
    assert_eq!(
        backend
            .progress(&[report(claimed_on(&attempt, node_id), 50)])
            .await?,
        vec![AttemptState::CancelRequested {
            reason: "caller gave up".to_owned(),
        }]
    );
    assert_eq!(
        entries_due_for(
            &fixture,
            running.call_id(),
            later(reported_at, Duration::from_secs(10))
        )
        .await?,
        Vec::new(),
        "a report of a stopping attempt does not bring back its Progress entry"
    );
    Ok(())
}

pub async fn f200_only_the_session_that_holds_the_registration_an_attempt_was_claimed_through_may_renew_or_rehome_it<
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
    let attempt = running.attempt();
    let owner_node = running.responder.node_id;
    let before = attempt_records(backend, running.call_id()).await?;
    let stranger_node = NodeId::generate();
    let foreign_registration = backend
        .register(Registration {
            client_id: "client-b".to_owned(),
            session_id: session("stranger-session"),
            node_id: stranger_node,
            ..running.responder.clone()
        })
        .await;
    assert!(
        matches!(foreign_registration, Err(BackendError::Conflict { .. })),
        "another client cannot take the registration to rehome the attempt: {foreign_registration:?}"
    );
    fixture.clock().advance(Duration::from_secs(10))?;

    assert_eq!(
        backend
            .progress(&[report(
                heartbeat(&attempt, "stranger-session", stranger_node),
                50
            )])
            .await?,
        vec![AttemptState::Gone],
        "a Session that holds no registration of the attempt is told it does not hold the attempt"
    );
    assert_eq!(
        attempt_records(backend, running.call_id()).await?,
        before,
        "the attempt keeps its Session, node and lease"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?.progress,
        None,
        "its report is not recorded"
    );
    assert_eq!(
        backend
            .progress(&[heartbeat(&attempt, "stranger-session", stranger_node)])
            .await?,
        vec![AttemptState::Gone]
    );

    assert_eq!(
        backend
            .progress(&[claimed_on(&attempt, owner_node)])
            .await?,
        vec![AttemptState::Running],
        "the Session the attempt was claimed on renews it"
    );

    let resumed_on = NodeId::generate();
    resume_registration(backend, &running.responder, "resumed-session", resumed_on).await?;
    assert_eq!(
        backend
            .progress(&[heartbeat(&attempt, "resumed-session", resumed_on)])
            .await?,
        vec![AttemptState::Running],
        "the Session that resumed the registration rehomes the attempt"
    );
    assert_eq!(
        backend
            .progress(&[claimed_on(&attempt, owner_node)])
            .await?,
        vec![AttemptState::Gone],
        "the Session it left no longer holds the registration, nor the attempt"
    );
    assert_eq!(
        attempt_records(backend, running.call_id())
            .await?
            .iter()
            .map(|(session_id, node_id, _)| (session_id.clone(), *node_id))
            .collect::<Vec<_>>(),
        vec![(session("resumed-session"), resumed_on)]
    );
    Ok(())
}

pub async fn f202_a_session_whose_registration_lease_lapsed_no_longer_holds_an_attempt_claimed_through_it<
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
    let attempt = running.attempt();
    let owner_node = running.responder.node_id;
    let resumed_on = NodeId::generate();
    fixture.clock().advance(Duration::from_secs(10))?;
    resume_registration(backend, &running.responder, "resumed-session", resumed_on).await?;
    fixture.clock().advance(Duration::from_secs(10))?;
    assert_eq!(
        backend
            .progress(&[claimed_on(&attempt, owner_node)])
            .await?,
        vec![AttemptState::Running],
        "the attempt's own Session renews it, 20 s in, whatever became of its registration"
    );
    let renewed = attempt_records(backend, running.call_id()).await?;
    fixture.clock().advance(Duration::from_secs(25))?;

    assert_eq!(
        backend
            .progress(&[heartbeat(&attempt, "resumed-session", resumed_on)])
            .await?,
        vec![AttemptState::Gone],
        "the Session of a registration whose lease has lapsed holds no attempt claimed through it, \
         though the attempt's lease is still live"
    );
    assert_eq!(
        attempt_records(backend, running.call_id()).await?,
        renewed,
        "the attempt keeps its Session, node and lease"
    );
    assert_eq!(
        backend
            .progress(&[claimed_on(&attempt, owner_node)])
            .await?,
        vec![AttemptState::Running],
        "the attempt's own Session still holds it"
    );
    Ok(())
}

/// A registration of the responder's `reg_id` by another client, on its own Session and node.
fn foreign_registration(responder: &Registration, stranger_node: NodeId) -> Registration {
    Registration {
        client_id: "client-b".to_owned(),
        session_id: session("stranger-session"),
        node_id: stranger_node,
        ..responder.clone()
    }
}

pub async fn f220_a_client_that_registers_the_lapsed_reg_id_of_another_does_not_hold_the_attempts_claimed_through_it<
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
    let attempt = running.attempt();
    let owner_node = running.responder.node_id;
    fixture.clock().advance(Duration::from_secs(20))?;
    assert_eq!(
        backend
            .progress(&[claimed_on(&attempt, owner_node)])
            .await?,
        vec![AttemptState::Running]
    );
    let renewed = attempt_records(backend, running.call_id()).await?;
    fixture.clock().advance(Duration::from_secs(15))?;
    let stranger_node = NodeId::generate();
    backend
        .register(foreign_registration(&running.responder, stranger_node))
        .await?;

    assert_eq!(
        backend
            .progress(&[report(
                heartbeat(&attempt, "stranger-session", stranger_node),
                50
            )])
            .await?,
        vec![AttemptState::Gone],
        "another client that registered the lapsed reg_id is told it does not hold the attempt"
    );
    assert_eq!(
        attempt_records(backend, running.call_id()).await?,
        renewed,
        "the attempt keeps its Session, node and lease"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?.progress,
        None,
        "its report is not recorded"
    );
    assert_eq!(
        backend
            .progress(&[claimed_on(&attempt, owner_node)])
            .await?,
        vec![AttemptState::Running],
        "the attempt's own Session still holds it"
    );
    Ok(())
}

pub async fn f221_a_client_that_registers_the_deregistered_reg_id_of_another_does_not_hold_the_attempts_claimed_through_it<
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
    let attempt = running.attempt();
    fixture.clock().advance(Duration::from_secs(10))?;
    backend.deregister(&running.responder.reg_id).await?;
    let before = attempt_records(backend, running.call_id()).await?;
    let stranger_node = NodeId::generate();
    backend
        .register(foreign_registration(&running.responder, stranger_node))
        .await?;

    assert_eq!(
        backend
            .progress(&[report(
                heartbeat(&attempt, "stranger-session", stranger_node),
                50
            )])
            .await?,
        vec![AttemptState::Gone],
        "another client that registered a deregistered reg_id is told it does not hold the attempt"
    );
    assert_eq!(
        attempt_records(backend, running.call_id()).await?,
        before,
        "the attempt keeps its Session, node and lease"
    );
    assert_eq!(
        record_of(backend, &running.call_id()).await?.progress,
        None,
        "its report is not recorded"
    );

    backend.deregister(&running.responder.reg_id).await?;
    let resumed_on = NodeId::generate();
    resume_registration(backend, &running.responder, "resumed-session", resumed_on).await?;
    assert_eq!(
        backend
            .progress(&[heartbeat(&attempt, "resumed-session", resumed_on)])
            .await?,
        vec![AttemptState::Running],
        "the owning client, registering its reg_id again, rehomes the attempt"
    );
    Ok(())
}

pub async fn f222_the_client_that_owns_a_lapsed_reg_id_registers_it_again_and_holds_its_attempts<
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
    let attempt = running.attempt();
    let owner_node = running.responder.node_id;
    fixture.clock().advance(Duration::from_secs(20))?;
    assert_eq!(
        backend
            .progress(&[claimed_on(&attempt, owner_node)])
            .await?,
        vec![AttemptState::Running]
    );
    fixture.clock().advance(Duration::from_secs(15))?;
    let resumed_on = NodeId::generate();
    resume_registration(backend, &running.responder, "resumed-session", resumed_on).await?;

    assert_eq!(
        backend
            .progress(&[heartbeat(&attempt, "resumed-session", resumed_on)])
            .await?,
        vec![AttemptState::Running],
        "the owning client registering its lapsed reg_id again rehomes the attempt"
    );
    assert_eq!(
        backend
            .progress(&[claimed_on(&attempt, owner_node)])
            .await?,
        vec![AttemptState::Gone],
        "the Session it left no longer holds the attempt"
    );
    Ok(())
}

pub(super) async fn attempt_records<B: Backend>(
    backend: &FaultyBackend<B>,
    call_id: CallId,
) -> Result<Vec<(SessionId, NodeId, Ts)>, ConformanceError> {
    Ok(record_of(backend, &call_id)
        .await?
        .branches
        .iter()
        .flat_map(|branch| {
            branch.attempts.iter().map(|attempt| {
                (
                    attempt.session_id.clone(),
                    attempt.node_id,
                    attempt.lease_expires_at,
                )
            })
        })
        .collect())
}

/// Re-binds the responder's registration to `session_text` and `node_id`, as a resume does.
async fn resume_registration<B: Backend>(
    backend: &FaultyBackend<B>,
    responder: &Registration,
    session_text: &str,
    node_id: NodeId,
) -> Result<(), ConformanceError> {
    backend
        .register(Registration {
            session_id: session(session_text),
            node_id,
            ..responder.clone()
        })
        .await?;
    Ok(())
}

pub async fn f209_an_acknowledgement_leaves_a_progress_entry_a_report_re_armed_after_its_claim<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let interval = Duration::from_secs(10);
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(
        &fixture,
        call_with_timers(
            backend,
            &op("acme.orders.v1.Orders/Create"),
            None,
            Some(10_000),
        )
        .await?,
    )
    .await?;
    let attempt = running.attempt();

    fixture.clock().set(later(conformance_start(), interval))?;
    let claim = ClaimId::generate();
    let claimed = backend
        .claim_expired(
            claim.clone(),
            ExpiryKind::Progress,
            10,
            super::scenarios::CLAIM_TTL,
        )
        .await?;
    assert_eq!(claimed.len(), 1, "the silent attempt's entry is claimed");

    let reported_at = fixture.clock().advance(Duration::from_secs(1))?;
    backend
        .progress(&[report(claimed_on(&attempt, running.responder.node_id), 40)])
        .await?;
    backend
        .ack_expired(
            ExpiryKind::Progress,
            &claim,
            &claimed
                .iter()
                .map(|entry| entry.id().clone())
                .collect::<Vec<_>>(),
        )
        .await?;

    assert_eq!(
        entries_due_for(&fixture, running.call_id(), later(reported_at, interval)).await?,
        vec![(ExpiryKind::Progress, ExpirySubject::Attempt(attempt))],
        "the acknowledgement did not remove the entry the report moved: it is due a progress interval after the report"
    );
    Ok(())
}
