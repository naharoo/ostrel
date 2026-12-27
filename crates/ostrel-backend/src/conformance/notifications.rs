use std::time::Duration;
use crate::conformance::samples::SampleDeadline as _;

use ostrel_gateway_proto::identifiers::CallId;
use ostrel_gateway_proto::ostrel::gateway::v1::{Executed, OutcomeCode, Progress};
use ostrel_values::NodeId;

use super::events::{await_event, next_event};
use super::samples::{
    ATTEMPT_LEASE_TTL, LEASE_TTL, claim_request, dispatch_to, group, new_call, op, package,
    registration, report_id, revision_write, seq, session,
};
use super::scenarios::{
    GROUP, call_outcome, entries_due_for, long_after_deadline, ok_result, record_of,
};
use super::{
    BackendFactory, ConformanceError, ConformanceFixture, FaultyBackend, conformance_start,
};
use crate::types::{
    AttemptProgress, AttemptResult, CallSelector, CallState, CancelRequest, Channel, Delivery,
    Event, EventStream, INBOX_CAPACITY, NewCall, Next, QueueGroup, Registration, ReportedProgress,
    Seq, StoredResult, SweepKind,
};
use crate::{Backend, BackendError};

fn create() -> ostrel_gateway_proto::identifiers::OpId {
    op("acme.orders.v1.Orders/Create")
}

fn call_changed(call_id: CallId, state: CallState) -> Event {
    Event::CallChanged { call_id, state }
}

/// The subscriptions that see a call's events: its queue's, its own and its attempt's node's.
struct CallSubscriptions<'a> {
    queue: &'a mut EventStream,
    call: &'a mut EventStream,
    node: &'a mut EventStream,
}

/// Asserts that dispatching, claiming, reporting progress of, cancelling and ending `call` publish their events.
async fn assert_call_events_are_published<B: Backend>(
    backend: &FaultyBackend<B>,
    call: &NewCall,
    responder: &Registration,
    events: CallSubscriptions<'_>,
) -> Result<(), ConformanceError> {
    let CallSubscriptions {
        queue: queue_events,
        call: call_events,
        node: node_events,
    } = events;
    backend.admit(call.clone()).await?;
    backend
        .dispatch(&call.call_id, dispatch_to(&group(GROUP), call.deadline()))
        .await?;
    assert_eq!(
        next_event(queue_events).await?,
        Event::Enqueued {
            op: create(),
            group: QueueGroup::Group(group(GROUP)),
        },
        "dispatch publishes Enqueued on the queue"
    );
    assert_eq!(
        next_event(call_events).await?,
        call_changed(call.call_id, CallState::Queued),
        "dispatch publishes CallChanged{{QUEUED}}"
    );

    let claimed = backend
        .claim_invocations(claim_request(responder, "claim-1", 1))
        .await?;
    assert_eq!(
        claimed.invocations.len(),
        1,
        "the responder claims the call"
    );
    assert_eq!(
        next_event(call_events).await?,
        call_changed(call.call_id, CallState::Running),
        "a claim publishes CallChanged{{RUNNING}}"
    );
    let attempt = claimed
        .invocations
        .first()
        .map(|invocation| invocation.attempt_ref.clone())
        .ok_or(ConformanceError::Setup {
            what: "the responder claims the call",
        })?;
    backend
        .progress(&[AttemptProgress {
            attempt_ref: attempt.clone(),
            session_id: responder.session_id.clone(),
            node_id: responder.node_id,
            lease_ttl: ATTEMPT_LEASE_TTL,
            progress: Some(ReportedProgress {
                id: report_id(1),
                progress: Progress {
                    percent: Some(50),
                    message: "half way".to_owned(),
                    at: None,
                },
            }),
        }])
        .await?;
    assert_eq!(
        next_event(call_events).await?,
        call_changed(call.call_id, CallState::Running),
        "a progress report publishes CallChanged{{RUNNING}}"
    );

    backend
        .cancel(
            CallSelector::CallId(call.call_id),
            CancelRequest {
                reason: "caller gave up".to_owned(),
                by: "client-a".to_owned(),
            },
        )
        .await?;
    assert_eq!(
        next_event(node_events).await?,
        Event::CancelAttempt {
            attempt: attempt.clone(),
            reason: "caller gave up".to_owned(),
        },
        "cancelling a running call publishes CancelAttempt to the attempt's node"
    );
    assert_eq!(
        next_event(call_events).await?,
        call_changed(call.call_id, CallState::Running),
        "cancelling a running call publishes CallChanged{{RUNNING}}"
    );
    backend
        .complete(&attempt, AttemptResult::Cancelled, Next::Final)
        .await?;
    assert_eq!(
        next_event(call_events).await?,
        call_changed(call.call_id, CallState::Completed),
        "the end of the call publishes CallChanged{{COMPLETED}}"
    );

    Ok(())
}

pub async fn f64_every_documented_event_is_published<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    let responder = registration(
        &session("responder-session"),
        NodeId::generate(),
        &group(GROUP),
        std::slice::from_ref(&create()),
    );
    let leaving = registration(
        &session("leaving-session"),
        NodeId::generate(),
        &group(GROUP),
        std::slice::from_ref(&create()),
    );
    let queue_channel = Channel::Queue {
        op: create(),
        group: QueueGroup::Group(group(GROUP)),
    };
    let mut contracts = backend.subscribe(&[Channel::Contracts]).await?;
    let mut membership = backend.subscribe(&[Channel::Membership]).await?;
    let mut queue_events = backend.subscribe(&[queue_channel]).await?;
    let mut call_events = backend.subscribe(&[Channel::Call(call.call_id)]).await?;
    let mut node_events = backend
        .subscribe(&[Channel::Node(responder.node_id)])
        .await?;

    backend
        .put_revision(revision_write(&package("acme.orders.v1"), "v1"), Seq::ZERO)
        .await?;
    assert_eq!(
        next_event(&mut contracts).await?,
        Event::ContractsChanged { seq: seq(1) },
        "a written revision publishes ContractsChanged"
    );

    backend.register(responder.clone()).await?;
    backend.register(leaving.clone()).await?;
    for what in ["registering", "registering again"] {
        assert_eq!(
            next_event(&mut membership).await?,
            Event::MembershipChanged { op: create() },
            "{what} publishes MembershipChanged"
        );
    }
    backend.deregister(&leaving.reg_id).await?;
    assert_eq!(
        next_event(&mut membership).await?,
        Event::MembershipChanged { op: create() },
        "deregistering publishes MembershipChanged"
    );

    assert_call_events_are_published(
        backend,
        &call,
        &responder,
        CallSubscriptions {
            queue: &mut queue_events,
            call: &mut call_events,
            node: &mut node_events,
        },
    )
    .await?;

    fixture.clock().advance(LEASE_TTL)?;
    assert_eq!(
        backend.sweep(SweepKind::Registrations, 10).await?,
        1,
        "the responder's registration expired"
    );
    assert_eq!(
        next_event(&mut membership).await?,
        Event::MembershipChanged { op: create() },
        "sweeping an expired registration publishes MembershipChanged"
    );

    backend
        .notify(Channel::Contracts, Event::ContractsChanged { seq: seq(7) })
        .await?;
    assert_eq!(
        next_event(&mut contracts).await?,
        Event::ContractsChanged { seq: seq(7) },
        "notify publishes its event on its channel"
    );
    Ok(())
}

pub async fn f65_a_call_completes_end_to_end_by_polling_with_notifications_dropped<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    fixture.faults().drop_notifications();
    let call = new_call(&create(), conformance_start());
    let responder = registration(
        &session("responder-session"),
        NodeId::generate(),
        &group(GROUP),
        std::slice::from_ref(&create()),
    );
    backend.register(responder.clone()).await?;
    let poll_interval = Duration::from_secs(1);

    backend.admit(call.clone()).await?;
    backend
        .dispatch(&call.call_id, dispatch_to(&group(GROUP), call.deadline()))
        .await?;
    let mut claimed = Vec::new();
    for poll in 1..=3 {
        fixture.clock().advance(poll_interval)?;
        claimed = backend
            .claim_invocations(claim_request(&responder, &format!("poll-{poll}"), 1))
            .await?
            .invocations;
        if !claimed.is_empty() {
            break;
        }
    }
    let attempt = claimed
        .first()
        .map(|invocation| invocation.attempt_ref.clone())
        .ok_or(ConformanceError::Setup {
            what: "the responder claims the call by polling",
        })?;
    fixture.clock().advance(poll_interval)?;
    backend
        .complete(&attempt, ok_result("done"), Next::Final)
        .await?;

    fixture.clock().advance(poll_interval)?;
    let record = record_of(backend, &call.call_id).await?;
    let outcome = call_outcome(call.call_id, OutcomeCode::Ok, Executed::Yes, 1);
    assert_eq!(
        (record.state, record.outcome.clone()),
        (CallState::Completed, Some(outcome.clone())),
        "polling the call finds it completed"
    );
    assert_eq!(
        backend.result(&call.call_id).await?,
        Some(StoredResult {
            outcome: Some(outcome),
            payload: b"done".to_vec(),
            branches: Vec::new(),
        }),
        "the caller reads the result by polling"
    );
    assert_eq!(
        entries_due_for(&fixture, call.call_id, long_after_deadline(&call)).await?,
        Vec::new(),
        "no entry of the completed call is left for a reaper to act on"
    );
    Ok(())
}

pub async fn f128_notify_publishes_on_its_channel_and_unsubscribe_stops_delivery<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call_id = CallId::generate();
    let other_call_id = CallId::generate();
    let mut watching_call = backend
        .subscribe(&[Channel::Call(call_id), Channel::Contracts])
        .await?;
    let mut watching_contracts = backend
        .subscribe(&[Channel::Contracts, Channel::Membership])
        .await?;

    backend
        .notify(
            Channel::Call(call_id),
            call_changed(call_id, CallState::Running),
        )
        .await?;
    assert_eq!(
        next_event(&mut watching_call).await?,
        call_changed(call_id, CallState::Running),
        "notify delivers to the subscriptions of its channel"
    );

    let mismatched = [
        (
            "an event its channel does not carry",
            Channel::Contracts,
            call_changed(call_id, CallState::Running),
        ),
        (
            "a change of another call",
            Channel::Call(call_id),
            call_changed(other_call_id, CallState::Running),
        ),
    ];
    for (what, channel, event) in mismatched {
        let rejected = backend.notify(channel, event).await;
        assert!(
            matches!(rejected, Err(BackendError::Invalid { .. })),
            "notifying {what} is invalid: {rejected:?}"
        );
    }

    backend.unsubscribe(&[Channel::Contracts]).await?;
    backend.unsubscribe(&[Channel::Call(other_call_id)]).await?;
    let rejected = backend.unsubscribe(&[]).await;
    assert!(
        matches!(rejected, Err(BackendError::Invalid { .. })),
        "unsubscribing from no channel is invalid: {rejected:?}"
    );
    backend
        .notify(Channel::Contracts, Event::ContractsChanged { seq: seq(1) })
        .await?;
    backend
        .notify(
            Channel::Call(call_id),
            call_changed(call_id, CallState::Completed),
        )
        .await?;
    backend
        .notify(
            Channel::Membership,
            Event::MembershipChanged { op: create() },
        )
        .await?;
    assert_eq!(
        next_event(&mut watching_call).await?,
        call_changed(call_id, CallState::Completed),
        "after unsubscribing from contracts, a subscription gets only its other channels"
    );
    assert_eq!(
        next_event(&mut watching_contracts).await?,
        Event::MembershipChanged { op: create() },
        "no subscription gets events of a channel unsubscribed from"
    );

    let mut resubscribed = backend.subscribe(&[Channel::Contracts]).await?;
    backend
        .notify(Channel::Contracts, Event::ContractsChanged { seq: seq(2) })
        .await?;
    await_event(&mut resubscribed, &Event::ContractsChanged { seq: seq(2) }).await?;
    Ok(())
}

pub async fn f204_a_dropped_subscription_leaves_the_other_subscriptions_of_its_channels_delivering<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call_id = CallId::generate();
    let other_call_id = CallId::generate();
    let dropped = backend
        .subscribe(&[Channel::Call(call_id), Channel::Call(other_call_id)])
        .await?;
    let mut kept = backend.subscribe(&[Channel::Call(call_id)]).await?;
    drop(dropped);

    backend
        .notify(
            Channel::Call(call_id),
            call_changed(call_id, CallState::Running),
        )
        .await?;
    assert_eq!(
        next_event(&mut kept).await?,
        call_changed(call_id, CallState::Running),
        "a subscription of the channel still delivers after another one of it was dropped"
    );

    drop(kept);
    let mut later = backend.subscribe(&[Channel::Call(call_id)]).await?;
    backend
        .notify(
            Channel::Call(call_id),
            call_changed(call_id, CallState::Completed),
        )
        .await?;
    assert_eq!(
        next_event(&mut later).await?,
        call_changed(call_id, CallState::Completed),
        "a channel whose subscriptions all dropped delivers to the next one"
    );
    Ok(())
}

pub async fn f472_a_subscription_whose_inbox_dropped_events_ends_what_it_kept_with_resumed<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut unread = backend.subscribe(&[Channel::Contracts]).await?;
    let mut witness = backend.subscribe(&[Channel::Contracts]).await?;
    let kept = u64::try_from(INBOX_CAPACITY).map_err(|_too_large| ConformanceError::Setup {
        what: "the inbox capacity fits a sequence number",
    })?;
    let last = kept + 2;

    for number in 1..=last {
        backend
            .notify(
                Channel::Contracts,
                Event::ContractsChanged { seq: seq(number) },
            )
            .await?;
    }
    await_event(&mut witness, &Event::ContractsChanged { seq: seq(last) }).await?;

    for number in 3..=last {
        assert_eq!(
            next_event(&mut unread).await?,
            Event::ContractsChanged { seq: seq(number) },
            "an inbox that overflowed keeps the newest events, oldest first"
        );
    }
    assert_eq!(
        next_event(&mut unread).await?,
        Event::Delivery(Delivery::Resumed),
        "an inbox that dropped events ends what it kept with Resumed, so its holder reads again"
    );
    Ok(())
}
