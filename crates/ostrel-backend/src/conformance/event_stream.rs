//! The events a node consumes: the `CancelAttempt` of every cause that stops an attempt, delivered to the
//! attempt's own node in order, and the state changes the retries, the waiting, the unassigned queue and the
//! Broadcast added.

use std::num::NonZeroU32;
use crate::conformance::samples::SampleDeadline as _;
use std::time::Duration;

use ostrel_gateway_proto::identifiers::{AttemptRef, CallId, OpId};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode;
use ostrel_values::{NodeId, Ts};

use super::events::{await_event, next_event};
use super::retrying::{
    cancel_request, claim_one, claimed_of, deadline_of, dispatch_attempt, of_attempt, of_call,
    queue_expired, register_responder, timed_out, timed_out_for_retry, wait_expired,
};
use super::samples::{
    ATTEMPT_LEASE_TTL, attempt_span_id, branches_to, dispatch_to, group, later, new_call, op,
    redelivery_until, registration, session, unicast_attempt,
};
use super::scenarios::{GROUP, decided, ok_result, run};
use super::{BackendFactory, ConformanceError, ConformanceFixture, conformance_start};
use crate::Backend;
use crate::types::{
    AttemptProgress, AttemptResult, AttemptState, CallSelector, CallState, CancelRequest,
    CancelResult, Channel, CollectRule, DispatchSpec, Event, EventStream, ExpiryKind, NewCall,
    Next, QueueGroup, ResolveReason, StreamDirection, StreamRef, Target, Transition,
};

const TIMER: Duration = Duration::from_secs(5);
const RESPONDER_SESSION: &str = "responder-session";
const RESUMED_SESSION: &str = "resumed-session";

fn create() -> OpId {
    op("acme.orders.v1.Orders/Create")
}

fn alerts() -> OpId {
    op("acme.alerts.v1.Alerts/Raise")
}

/// A heartbeat of `attempt` from the Session `session_name` on `node_id`.
pub(super) fn heartbeat(
    attempt: &AttemptRef,
    session_name: &str,
    node_id: NodeId,
) -> AttemptProgress {
    AttemptProgress {
        attempt_ref: attempt.clone(),
        session_id: session(session_name),
        node_id,
        lease_ttl: ATTEMPT_LEASE_TTL,
        progress: None,
    }
}

/// Asserts that nothing arrives on `events` before a sentinel the suite publishes on `channel` after the action
/// under test, which the subscription must deliver after everything the action caused. The silence is proved by
/// the event that comes next, never by a wait.
pub(super) async fn assert_silent(
    backend: &dyn Backend,
    channel: Channel,
    events: &mut EventStream,
    what: &str,
) -> Result<(), ConformanceError> {
    let sentinel = match &channel {
        Channel::Call(call_id) => Event::StreamActivity {
            stream: StreamRef {
                call_id: *call_id,
                direction: StreamDirection::Up,
            },
        },
        Channel::Node(_) | Channel::Contracts | Channel::Membership | Channel::Queue { .. } => {
            Event::CancelAttempt {
                attempt: unicast_attempt(CallId::generate(), 1),
                reason: "conformance silence sentinel".to_owned(),
            }
        }
    };
    backend.notify(channel, sentinel.clone()).await?;
    let first = next_event(events).await?;
    assert_eq!(first, sentinel, "{what}");
    Ok(())
}

/// Checks the harness, and nothing of the adapter: a subscription whose notifications the fault injector drops
/// answers one poll with nothing, because the faulty stream discards what it is polled for. It pins that the
/// injector is armed before a test goes on to show what recovers a lost notification (a heartbeat); no
/// adapter code is exercised by it.
pub(super) async fn assert_injector_discards(events: &mut EventStream, what: &str) {
    let delivered =
        std::future::poll_fn(|cx| std::task::Poll::Ready(events.as_mut().poll_next(cx).is_ready()))
            .await;
    assert!(!delivered, "{what}");
}

fn cancel_attempt(attempt: &AttemptRef, reason: &str) -> Event {
    Event::CancelAttempt {
        attempt: attempt.clone(),
        reason: reason.to_owned(),
    }
}

fn call_changed(call_id: CallId, state: CallState) -> Event {
    Event::CallChanged { call_id, state }
}

fn enqueued(op: &OpId, group_name: &str) -> Event {
    Event::Enqueued {
        op: op.clone(),
        group: QueueGroup::Group(group(group_name)),
    }
}

/// What stops a running attempt, with the reason its node is told.
#[derive(Debug, Clone, Copy)]
enum Cause {
    Cancel,
    Deadline,
    AttemptTimeout,
    ProgressTimeout,
    Failure,
}

impl Cause {
    const ALL: [Self; 5] = [
        Self::Cancel,
        Self::Deadline,
        Self::AttemptTimeout,
        Self::ProgressTimeout,
        Self::Failure,
    ];

    fn reason(self) -> &'static str {
        match self {
            Self::Cancel => "caller gave up",
            Self::Deadline => "DEADLINE",
            Self::AttemptTimeout => "ATTEMPT_TIMEOUT",
            Self::ProgressTimeout => "PROGRESS_TIMEOUT",
            Self::Failure => "INTERNAL",
        }
    }

    /// A call of [`create`] admitted at `at` whose timers and deadline come due within [`TIMER`].
    #[expect(
        clippy::expect_used,
        reason = "a sample call always has a policy snapshot"
    )]
    fn call(at: Ts) -> NewCall {
        let mut call = new_call(&create(), at);
        let policy = call
            .record
            .policy
            .as_mut()
            .expect("a sample call always has a policy snapshot");
        policy.attempt_timeout_ms = Some(5_000);
        policy.progress_interval_ms = Some(5_000);
        call.timeout = TIMER;
        call
    }

    /// Makes the cause happen to the running call.
    async fn happen<B: Backend>(
        self,
        fixture: &ConformanceFixture<B>,
        call_id: CallId,
        attempt: &AttemptRef,
    ) -> Result<(), ConformanceError> {
        let backend = fixture.backend();
        let resolve = match self {
            Self::Cancel => {
                let stopped = backend
                    .cancel(CallSelector::CallId(call_id), cancel_request())
                    .await?;
                assert!(
                    matches!(stopped, CancelResult::Stopping { .. }),
                    "the cancel stops the running attempt: {stopped:?}"
                );
                return Ok(());
            }
            Self::Deadline => deadline_of(call_id),
            Self::AttemptTimeout => timed_out(
                attempt,
                Next::Stop {
                    pending_outcome: decided(OutcomeCode::DeadlineExceeded, "ATTEMPT_TIMEOUT"),
                },
            ),
            Self::ProgressTimeout => of_attempt(
                ResolveReason::ProgressMissed,
                attempt,
                Next::Stop {
                    pending_outcome: decided(OutcomeCode::ResponderFailed, "PROGRESS_TIMEOUT"),
                },
            ),
            Self::Failure => of_call(
                ResolveReason::Fail {
                    outcome: decided(OutcomeCode::Internal, "KEY_UNAVAILABLE"),
                },
                call_id,
                Next::Final,
            ),
        };
        if !matches!(self, Self::Failure) {
            fixture.clock().set(later(conformance_start(), TIMER))?;
        }
        let applied = backend.resolve(resolve).await?;
        assert!(
            matches!(applied, Transition::Applied(_)),
            "the cause stops the attempt: {applied:?}"
        );
        Ok(())
    }
}

/// How the node holding the attempt listens when the cause happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Listening {
    /// Subscribed before, on the node that claimed the attempt.
    Claimer,
    /// Subscribed before, on the node the attempt was re-homed to.
    NewNode,
    /// Subscribes only after the cause happened.
    Late,
    /// Subscribed before, but the notifications are lost.
    Lossy,
}

async fn a_cause_reaches_the_attempts_node<F: BackendFactory>(
    factory: &F,
    cause: Cause,
    listening: Listening,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, Cause::call(conformance_start())).await?;
    let attempt = running.attempt();
    let claimer = running.responder.node_id;
    let (session_name, holder) = if listening == Listening::NewNode {
        (RESUMED_SESSION, NodeId::generate())
    } else {
        (RESPONDER_SESSION, claimer)
    };
    if listening == Listening::NewNode {
        backend
            .register(crate::types::Registration {
                session_id: session(session_name),
                node_id: holder,
                ..running.responder.clone()
            })
            .await?;
        assert_eq!(
            backend
                .progress(&[heartbeat(&attempt, session_name, holder)])
                .await?,
            vec![AttemptState::Running],
            "a heartbeat from the new node re-homes the attempt"
        );
    }
    let other_node = NodeId::generate();
    let mut elsewhere = backend.subscribe(&[Channel::Node(other_node)]).await?;
    let mut left_behind = backend.subscribe(&[Channel::Node(claimer)]).await?;
    let mut listener = match listening {
        Listening::Late => None,
        Listening::Claimer | Listening::NewNode | Listening::Lossy => {
            Some(backend.subscribe(&[Channel::Node(holder)]).await?)
        }
    };
    if listening == Listening::Lossy {
        fixture.faults().drop_notifications();
    }

    cause.happen(&fixture, running.call_id(), &attempt).await?;

    let mut listener = match listener.take() {
        Some(listener) => listener,
        None => backend.subscribe(&[Channel::Node(holder)]).await?,
    };
    match listening {
        Listening::Claimer | Listening::NewNode => {
            assert_eq!(
                next_event(&mut listener).await?,
                cancel_attempt(&attempt, cause.reason()),
                "{cause:?}: the node holding the attempt is told its reason"
            );
        }
        Listening::Lossy => {
            assert_injector_discards(
                &mut listener,
                "the injector discards the notification the transition published",
            )
            .await;
        }
        // A connection may still hand a late subscriber a hint published just before it subscribed; only a
        // subscriber that gets no hint at all is pinned, by `Lossy`.
        Listening::Late => {}
    }
    if listening == Listening::Lossy {
        assert_injector_discards(
            &mut elsewhere,
            "the injector discards the notification for the other node too",
        )
        .await;
    } else {
        assert_silent(
            backend,
            Channel::Node(other_node),
            &mut elsewhere,
            "another node is told nothing",
        )
        .await?;
    }
    if listening == Listening::NewNode {
        assert_silent(
            backend,
            Channel::Node(claimer),
            &mut left_behind,
            "the node the attempt left is told nothing",
        )
        .await?;
    }
    assert_eq!(
        backend
            .progress(&[heartbeat(&attempt, session_name, holder)])
            .await?,
        vec![AttemptState::CancelRequested {
            reason: cause.reason().to_owned(),
        }],
        "{cause:?}: the heartbeat answers the reason whatever the events did"
    );
    Ok(())
}

pub async fn f183_every_cause_that_stops_an_attempt_tells_the_node_holding_it_its_reason<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for cause in Cause::ALL {
        for listening in [Listening::Claimer, Listening::NewNode] {
            a_cause_reaches_the_attempts_node(factory, cause, listening).await?;
        }
    }
    Ok(())
}

pub async fn f184_a_subscriber_that_missed_the_event_still_learns_the_reason_from_its_heartbeat<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    for cause in Cause::ALL {
        for listening in [Listening::Late, Listening::Lossy] {
            a_cause_reaches_the_attempts_node(factory, cause, listening).await?;
        }
    }
    Ok(())
}

pub async fn f185_the_events_of_one_attempt_arrive_in_the_order_its_reasons_came<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let running = run(&fixture, Cause::call(conformance_start())).await?;
    let attempt = running.attempt();
    let node_id = running.responder.node_id;
    let mut node_events = backend.subscribe(&[Channel::Node(node_id)]).await?;

    Cause::AttemptTimeout
        .happen(&fixture, running.call_id(), &attempt)
        .await?;
    Cause::Cancel
        .happen(&fixture, running.call_id(), &attempt)
        .await?;
    assert_eq!(
        next_event(&mut node_events).await?,
        cancel_attempt(&attempt, Cause::AttemptTimeout.reason()),
        "the attempt is first told it timed out"
    );
    assert_eq!(
        next_event(&mut node_events).await?,
        cancel_attempt(&attempt, Cause::Cancel.reason()),
        "then that the caller cancelled, which replaces the timeout"
    );
    let again = backend
        .cancel(
            CallSelector::CallId(running.call_id()),
            CancelRequest {
                reason: "again".to_owned(),
                by: "client-a".to_owned(),
            },
        )
        .await?;
    assert!(
        matches!(again, CancelResult::Stopping { .. }),
        "the attempt is still stopping: {again:?}"
    );
    assert_silent(
        backend,
        Channel::Node(node_id),
        &mut node_events,
        "a second cancel adds no event",
    )
    .await?;
    assert_eq!(
        backend
            .progress(&[heartbeat(&attempt, RESPONDER_SESSION, node_id)])
            .await?,
        vec![AttemptState::CancelRequested {
            reason: Cause::Cancel.reason().to_owned(),
        }],
        "the heartbeat answers the latest reason"
    );
    Ok(())
}

/// Reads the next state changes of a call, which must be exactly `expected`, in order.
async fn assert_changes(
    events: &mut EventStream,
    call_id: CallId,
    expected: &[CallState],
    what: &str,
) -> Result<(), ConformanceError> {
    for state in expected {
        assert_eq!(
            next_event(events).await?,
            call_changed(call_id, *state),
            "{what}: CallChanged{{{state:?}}}"
        );
    }
    Ok(())
}

pub async fn f186_a_retry_and_a_redelivery_publish_each_state_they_put_the_call_in<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_retry_publishes_backoff_and_its_dispatch(factory).await?;
    a_redelivery_publishes_the_queue_it_returns_to(factory).await
}

/// Asserts that the call went back to the queue of its group: `QUEUED` on the call and `Enqueued` on the queue.
async fn assert_queued_again(
    calls: &mut EventStream,
    queue_events: &mut EventStream,
    call_id: CallId,
    what: &str,
) -> Result<(), ConformanceError> {
    assert_changes(calls, call_id, &[CallState::Queued], what).await?;
    assert_eq!(
        next_event(queue_events).await?,
        enqueued(&create(), GROUP),
        "{what}: the group's queue learns of the invocation"
    );
    Ok(())
}

async fn a_retry_publishes_backoff_and_its_dispatch<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    let call_id = call.call_id;
    let mut calls = backend.subscribe(&[Channel::Call(call_id)]).await?;
    let mut queue_events = backend
        .subscribe(&[Channel::Queue {
            op: create(),
            group: QueueGroup::Group(group(GROUP)),
        }])
        .await?;
    let running = run(&fixture, call).await?;
    assert_queued_again(&mut calls, &mut queue_events, call_id, "dispatching").await?;
    assert_changes(&mut calls, call_id, &[CallState::Running], "claiming").await?;

    let retry_at = later(conformance_start(), Duration::from_secs(2));
    backend
        .complete(
            &running.attempt(),
            super::scenarios::app_error(true),
            Next::RetryAt(retry_at),
        )
        .await?;
    assert_changes(
        &mut calls,
        call_id,
        &[CallState::Backoff],
        "a retry puts the call in BACKOFF",
    )
    .await?;

    fixture.clock().set(retry_at)?;
    assert_eq!(
        claimed_of(backend, ExpiryKind::RetryDue).await?.len(),
        1,
        "the reaper claims the RetryDue entry"
    );
    let dispatched = backend
        .dispatch(&call_id, dispatch_attempt(2, running.call.deadline()))
        .await?;
    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "{dispatched:?}"
    );
    assert_queued_again(
        &mut calls,
        &mut queue_events,
        call_id,
        "the dispatch of the retry",
    )
    .await?;
    let second = claim_one(backend, &running.responder, "second", ATTEMPT_LEASE_TTL)
        .await?
        .ok_or(ConformanceError::Setup {
            what: "the responder claims the retry",
        })?;
    assert_changes(
        &mut calls,
        call_id,
        &[CallState::Running],
        "claiming the retry",
    )
    .await?;
    backend
        .complete(&second.attempt_ref, ok_result("done"), Next::Final)
        .await?;
    assert_changes(
        &mut calls,
        call_id,
        &[CallState::Completed],
        "the end of the call",
    )
    .await
}

async fn a_redelivery_publishes_the_queue_it_returns_to<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    let call_id = call.call_id;
    let mut calls = backend.subscribe(&[Channel::Call(call_id)]).await?;
    let mut queue_events = backend
        .subscribe(&[Channel::Queue {
            op: create(),
            group: QueueGroup::Group(group(GROUP)),
        }])
        .await?;
    let running = run(&fixture, call).await?;
    assert_queued_again(&mut calls, &mut queue_events, call_id, "dispatching").await?;
    assert_changes(&mut calls, call_id, &[CallState::Running], "claiming").await?;

    backend
        .complete(
            &running.attempt(),
            super::scenarios::app_error(true),
            redelivery_until(running.call.deadline()),
        )
        .await?;
    assert_queued_again(
        &mut calls,
        &mut queue_events,
        call_id,
        "a redelivery puts the call back in the queue",
    )
    .await?;
    let again = claim_one(backend, &running.responder, "again", ATTEMPT_LEASE_TTL)
        .await?
        .ok_or(ConformanceError::Setup {
            what: "the responder claims the redelivery",
        })?;
    assert_changes(
        &mut calls,
        call_id,
        &[CallState::Running],
        "claiming the redelivery",
    )
    .await?;
    backend
        .complete(&again.attempt_ref, ok_result("done"), Next::Final)
        .await?;
    assert_changes(
        &mut calls,
        call_id,
        &[CallState::Completed],
        "the end of the call",
    )
    .await
}

pub async fn f187_an_attempt_stopped_for_a_retry_and_a_retry_before_a_claim_publish_their_changes<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let call = new_call(&create(), conformance_start());
    let call_id = call.call_id;
    let mut calls = backend.subscribe(&[Channel::Call(call_id)]).await?;
    timed_out_for_retry(
        &fixture,
        call,
        Duration::ZERO,
        Duration::from_secs(120),
        Duration::from_secs(2),
    )
    .await?;
    assert_changes(
        &mut calls,
        call_id,
        &[CallState::Queued, CallState::Running, CallState::Backoff],
        "dispatching, claiming and an attempt that stops for a retry",
    )
    .await?;

    let expiry = later(conformance_start(), Duration::from_secs(20));
    let retry_at = later(expiry, Duration::from_secs(2));
    let queued = new_call(&create(), fixture.backend().now().await?);
    let queued_id = queued.call_id;
    let mut queued_calls = backend.subscribe(&[Channel::Call(queued_id)]).await?;
    backend.admit(queued.clone()).await?;
    backend
        .dispatch(&queued_id, dispatch_to(&group(GROUP), expiry))
        .await?;
    fixture.clock().set(expiry)?;
    let retried = backend
        .resolve(queue_expired(
            &unicast_attempt(queued_id, 1),
            OutcomeCode::Overloaded,
            Next::RetryAt(retry_at),
        ))
        .await?;
    assert!(matches!(retried, Transition::Applied(_)), "{retried:?}");
    assert_changes(
        &mut queued_calls,
        queued_id,
        &[CallState::Queued, CallState::Backoff],
        "dispatching and a retry before any claim",
    )
    .await
}

fn wait_end() -> Ts {
    later(conformance_start(), Duration::from_secs(30))
}

pub async fn f188_waiting_and_the_unassigned_queue_publish_the_changes_they_make<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    a_responder_that_appears_takes_a_waiting_call(factory).await?;
    the_end_of_a_wait_completes_its_call(factory).await?;
    the_unassigned_queue_announces_its_invocation(factory).await
}

async fn a_responder_that_appears_takes_a_waiting_call<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let waiting = new_call(&create(), conformance_start());
    let waiting_id = waiting.call_id;
    let mut waiting_events = backend.subscribe(&[Channel::Call(waiting_id)]).await?;
    let mut group_queue = backend
        .subscribe(&[Channel::Queue {
            op: create(),
            group: QueueGroup::Group(group(GROUP)),
        }])
        .await?;
    backend.admit(waiting.clone()).await?;
    backend.wait_one(&waiting_id, wait_end(), None).await?;
    assert_changes(
        &mut waiting_events,
        waiting_id,
        &[CallState::Waiting],
        "waiting for a responder",
    )
    .await?;
    let dispatched = backend
        .dispatch(&waiting_id, dispatch_to(&group(GROUP), waiting.deadline()))
        .await?;
    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "{dispatched:?}"
    );
    assert_changes(
        &mut waiting_events,
        waiting_id,
        &[CallState::Queued],
        "a responder appeared",
    )
    .await?;
    assert_eq!(
        next_event(&mut group_queue).await?,
        enqueued(&create(), GROUP),
        "the group's queue learns of the call that stopped waiting"
    );
    Ok(())
}

async fn the_end_of_a_wait_completes_its_call<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let expiring = new_call(&create(), conformance_start());
    let expiring_id = expiring.call_id;
    let mut expiring_events = backend.subscribe(&[Channel::Call(expiring_id)]).await?;
    backend.admit(expiring.clone()).await?;
    backend.wait_one(&expiring_id, wait_end(), None).await?;
    assert_changes(
        &mut expiring_events,
        expiring_id,
        &[CallState::Waiting],
        "waiting for a responder",
    )
    .await?;
    fixture.clock().set(wait_end())?;
    let expired = backend
        .resolve(wait_expired(expiring_id, Next::Final))
        .await?;
    assert!(matches!(expired, Transition::Applied(_)), "{expired:?}");
    assert_changes(
        &mut expiring_events,
        expiring_id,
        &[CallState::Completed],
        "the end of a wait",
    )
    .await?;
    Ok(())
}

async fn the_unassigned_queue_announces_its_invocation<F: BackendFactory>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let assigned = new_call(&create(), conformance_start());
    let assigned_id = assigned.call_id;
    let mut unassigned_queue = backend
        .subscribe(&[Channel::Queue {
            op: create(),
            group: QueueGroup::Unassigned,
        }])
        .await?;
    let mut assigned_events = backend.subscribe(&[Channel::Call(assigned_id)]).await?;
    backend.admit(assigned.clone()).await?;
    backend
        .dispatch(
            &assigned_id,
            DispatchSpec {
                target: Target::Unassigned {
                    span_id: attempt_span_id(),
                    allowed_groups: None,
                },
                ..dispatch_to(&group(GROUP), assigned.deadline())
            },
        )
        .await?;
    assert_eq!(
        next_event(&mut unassigned_queue).await?,
        Event::Enqueued {
            op: create(),
            group: QueueGroup::Unassigned,
        },
        "the unassigned queue of the op learns of the call"
    );
    assert_changes(
        &mut assigned_events,
        assigned_id,
        &[CallState::Queued],
        "the dispatch to the unassigned queue",
    )
    .await?;
    let responder = register_responder(backend, "claiming-session", &assigned).await?;
    claim_one(backend, &responder, "from-unassigned", ATTEMPT_LEASE_TTL)
        .await?
        .ok_or(ConformanceError::Setup {
            what: "a group claims from the unassigned queue",
        })?;
    assert_changes(
        &mut assigned_events,
        assigned_id,
        &[CallState::Running],
        "the claim from the unassigned queue",
    )
    .await
}

pub async fn f189_a_broadcast_publishes_its_dispatch_its_decision_and_the_cancel_of_its_branches<
    F: BackendFactory,
>(
    factory: &F,
) -> Result<(), ConformanceError> {
    let fixture = ConformanceFixture::new(factory).await?;
    let backend = fixture.backend();
    let mut call = new_call(&alerts(), conformance_start());
    if let Some(policy) = call.record.policy.as_mut() {
        policy.dispatch = Dispatch::Broadcast.into();
    }
    let call_id = call.call_id;
    let mut calls = backend.subscribe(&[Channel::Call(call_id)]).await?;
    let mut eu_queue = backend
        .subscribe(&[Channel::Queue {
            op: alerts(),
            group: QueueGroup::Group(group("eu")),
        }])
        .await?;
    let mut us_queue = backend
        .subscribe(&[Channel::Queue {
            op: alerts(),
            group: QueueGroup::Group(group("us")),
        }])
        .await?;
    let eu = registration(
        &session("eu-session"),
        NodeId::generate(),
        &group("eu"),
        std::slice::from_ref(&alerts()),
    );
    let us = registration(
        &session("us-session"),
        NodeId::generate(),
        &group("us"),
        std::slice::from_ref(&alerts()),
    );
    let mut us_node = backend.subscribe(&[Channel::Node(us.node_id)]).await?;
    backend.register(eu.clone()).await?;
    backend.register(us.clone()).await?;
    backend.admit(call.clone()).await?;
    let dispatched = backend
        .dispatch(
            &call_id,
            DispatchSpec {
                target: Target::Broadcast {
                    branches: branches_to(vec![group("eu"), group("us")]),
                },
                collect: Some(CollectRule::Quorum(NonZeroU32::MIN)),
                ..dispatch_to(&group("unused"), call.deadline())
            },
        )
        .await?;
    assert!(
        matches!(dispatched, Transition::Applied(_)),
        "{dispatched:?}"
    );
    assert_changes(
        &mut calls,
        call_id,
        &[CallState::Queued],
        "dispatching a Broadcast",
    )
    .await?;
    assert_eq!(
        next_event(&mut eu_queue).await?,
        enqueued(&alerts(), "eu"),
        "the queue of each group learns of its branch"
    );
    assert_eq!(next_event(&mut us_queue).await?, enqueued(&alerts(), "us"));

    let eu_branch = claim_one(backend, &eu, "eu-claim", ATTEMPT_LEASE_TTL)
        .await?
        .ok_or(ConformanceError::Setup {
            what: "the eu responder claims its branch",
        })?;
    let us_branch = claim_one(backend, &us, "us-claim", ATTEMPT_LEASE_TTL)
        .await?
        .ok_or(ConformanceError::Setup {
            what: "the us responder claims its branch",
        })?;
    await_event(&mut calls, &call_changed(call_id, CallState::Running)).await?;
    backend
        .complete(&eu_branch.attempt_ref, ok_result("e"), Next::Final)
        .await?;
    assert_eq!(
        next_event(&mut us_node).await?,
        cancel_attempt(&us_branch.attempt_ref, "COLLECT_SATISFIED"),
        "the branch left running when the policy is satisfied is told to cancel"
    );
    assert_eq!(
        backend.call(&call_id).await?.map(|record| record.state),
        Some(CallState::Running),
        "a Broadcast decided while a branch still stops is not complete yet"
    );
    backend
        .complete(
            &us_branch.attempt_ref,
            AttemptResult::Cancelled,
            Next::Final,
        )
        .await?;
    await_event(&mut calls, &call_changed(call_id, CallState::Completed)).await?;
    Ok(())
}
