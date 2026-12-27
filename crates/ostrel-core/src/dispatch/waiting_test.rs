use crate::dispatch::retry_timers::RetryTimers;
use std::sync::Arc;
use std::time::Duration;

use ostrel_backend::types::{
    CallState, DispatchSpec, ExpiryId, ExpiryKind, ExpirySubject, Next, Resolve, ResolveReason,
    ResolveTarget, Target,
};
use ostrel_backend::{Backend, ManualClock};
use ostrel_gateway_proto::identifiers::{AttemptNumber, AttemptRef, Branch, CallId};
use ostrel_gateway_proto::ostrel::Dispatch;
use ostrel_gateway_proto::ostrel::gateway::v1::OutcomeCode;
use ostrel_values::Ts;

use super::super::mod_test::{
    Fixture, dispatchable, dispatcher, first, fixture_with_clocks, group, housekeeping,
};
use super::super::{DispatchableCall, Dispatched, Dispatcher, PreClaimOutcome, expire_unclaimed};
use crate::retry_decision::BackoffDraw;
use crate::test_backend::FakeCall;
use crate::test_support::{asking_node, backend_clock, local_clock};

const PATIENT: &str = "acme.orders.v1.Orders/Patient";
const PATIENT_DURABLE: &str = "acme.orders.v1.Orders/PatientDurable";
const PATIENT_PINNED_DURABLE: &str = "acme.orders.v1.Orders/PatientPinnedDurable";
const PATIENT_ORDERED_DURABLE: &str = "acme.orders.v1.Orders/PatientOrderedDurable";
const PATIENT_RETRYING: &str = "acme.orders.v1.Orders/PatientRetrying";
const PATIENT_SINGLE_ATTEMPT: &str = "acme.orders.v1.Orders/PatientSingleAttempt";
const WAIT: Duration = Duration::from_secs(5);

async fn patient(op: &str) -> (Fixture, Arc<ManualClock>) {
    let backend_time = backend_clock();
    let fixture = fixture_with_clocks(op, local_clock(), Arc::clone(&backend_time)).await;
    (fixture, backend_time)
}

fn after(at: Ts, by: Duration) -> Ts {
    Ts::try_from(at.unix_micros() + i64::try_from(by.as_micros()).expect("a small duration"))
        .expect("the test instant is valid")
}

fn wait_until(fixture: &Fixture) -> Ts {
    after(fixture.admitted.admitted_at, WAIT)
}

fn recheck_after(fixture: &Fixture, until: Ts) -> Ts {
    let now = Ts::try_from(fixture.backend.now_micros()).expect("the test instant is valid");
    until.min(after(
        now,
        housekeeping().wait_recheck_interval.as_duration(),
    ))
}

/// What a dispatch of a waiting call to the group `eu` answers: the invocation waits there until the end of
/// the wait or a claim grace from now, whichever is later.
fn queued_in_eu(fixture: &Fixture) -> Dispatched {
    let now = Ts::try_from(fixture.backend.now_micros()).expect("the test instant is valid");
    Dispatched::Queued {
        group: "eu".parse().expect("the group name is valid"),
        queue_expires_at: wait_until(fixture)
            .max(after(now, housekeeping().claim_grace.as_duration())),
    }
}

fn wait_entry(fixture: &Fixture) -> Option<(ExpiryId, Ts)> {
    fixture.backend.expiry_entry(
        ExpiryKind::Wait,
        &ExpirySubject::Call(fixture.admitted.call_id),
    )
}

async fn waiting(fixture: &Fixture) -> Dispatched {
    fixture
        .backend
        .set_members(&fixture.admitted.op, Vec::new());
    dispatcher(fixture, first())
        .dispatch(&dispatchable(fixture))
        .await
        .expect("the call waits")
}

#[tokio::test]
async fn an_at_most_once_call_with_no_usable_group_waits_until_the_end_of_its_wait() {
    let (fixture, _) = patient(PATIENT).await;
    let until = wait_until(&fixture);

    let dispatched = waiting(&fixture).await;

    assert_eq!(dispatched, Dispatched::Waiting { until });
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Members {
                op: fixture.admitted.op.clone(),
                asker: asking_node()
            },
            FakeCall::Call {
                call_id: fixture.admitted.call_id
            },
            FakeCall::Wait {
                call_id: fixture.admitted.call_id,
                until,
                recheck_at: Some(recheck_after(&fixture, until)),
            },
        ]
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Waiting)
    );
}

#[tokio::test]
async fn an_at_least_once_call_with_no_usable_group_is_queued_for_any_group_until_the_end_of_its_wait()
 {
    let (fixture, _) = patient(PATIENT_DURABLE).await;
    let until = wait_until(&fixture);

    let dispatched = waiting(&fixture).await;

    assert_eq!(
        dispatched,
        Dispatched::QueuedUnassigned {
            queue_expires_at: until
        }
    );
    assert_eq!(
        fixture.backend.take_calls().last(),
        Some(&FakeCall::Dispatch {
            call_id: fixture.admitted.call_id,
            spec: DispatchSpec {
                prefer: None,
                target: Target::Unassigned {
                    span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
                    allowed_groups: None
                },
                attempt: AttemptNumber::FIRST,
                queue_expires_at: until,
                avoid_session: None,
                collect: None,
            },
        })
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
}

#[tokio::test]
async fn a_dispatch_into_a_queue_while_no_group_is_usable_draws_one_id_for_its_attempt_and_sends_it()
 {
    for (op, queue) in [
        (PATIENT_DURABLE, "any group"),
        (PATIENT_PINNED_DURABLE, "the pinned group"),
        (PATIENT_ORDERED_DURABLE, "the preferred groups"),
    ] {
        let (fixture, _) = patient(op).await;
        fixture
            .backend
            .set_members(&fixture.admitted.op, Vec::new());
        let next = std::sync::atomic::AtomicU64::new(40);
        let draw = crate::span_id_draw::SpanIdDraw {
            below: &|_bound| next.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
        };

        dispatcher(&fixture, first())
            .drawing_span_ids_by(draw)
            .dispatch(&dispatchable(&fixture))
            .await
            .expect("the call is queued");

        let sent = fixture.backend.take_calls().into_iter().find_map(|call| {
            if let FakeCall::Dispatch { spec, .. } = call {
                Some(spec.target)
            } else {
                None
            }
        });
        let drawn = ostrel_backend::types::SpanId::from_nonzero(
            std::num::NonZeroU64::new(41).expect("forty-one is not zero"),
        );
        let (shape, span_id) = match sent {
            Some(Target::Group { span_id, .. }) => ("the pinned group", span_id),
            Some(Target::Unassigned {
                span_id,
                allowed_groups: None,
            }) => ("any group", span_id),
            Some(Target::Unassigned {
                span_id,
                allowed_groups: Some(_),
            }) => ("the preferred groups", span_id),
            other => panic!("{queue}: the dispatch sent {other:?}"),
        };
        assert_eq!(shape, queue, "{op}: the queue the dispatch names");
        assert_eq!(span_id, drawn, "{queue}: the id sent is the one drawn");
        assert_eq!(
            next.load(std::sync::atomic::Ordering::SeqCst),
            41,
            "{queue}: the draw is asked once"
        );
    }
}

#[tokio::test]
async fn a_wait_that_a_group_ends_dispatches_the_call_and_removes_the_wait() {
    let (fixture, _) = patient(PATIENT).await;
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 1, 4)]);

    let dispatched = dispatcher(&fixture, first())
        .wait_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the waiting call is dispatched");

    assert_eq!(dispatched, queued_in_eu(&fixture));
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
    assert_eq!(wait_entry(&fixture), None);
}

#[tokio::test]
async fn a_wait_whose_group_leaves_between_the_reapers_two_reads_is_dispatched_on_the_membership_the_reaper_read()
 {
    let (fixture, _) = patient(PATIENT).await;
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    fixture
        .backend
        .script_members([vec![group("eu", 1, 4)], Vec::new()]);

    let dispatched = dispatcher(&fixture, first())
        .wait_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the waiting call is dispatched");

    assert_eq!(dispatched, queued_in_eu(&fixture));
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
    assert_eq!(wait_entry(&fixture), None);
}

#[tokio::test]
async fn a_wait_that_is_not_over_and_finds_no_group_is_rescheduled() {
    let (fixture, backend_time) = patient(PATIENT).await;
    let until = wait_until(&fixture);
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    backend_time.advance(Duration::from_secs(2)).unwrap();
    fixture.backend.take_calls();

    let dispatched = dispatcher(&fixture, first())
        .wait_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the wait is rescheduled");

    assert_eq!(dispatched, Dispatched::Waiting { until });
    assert_eq!(
        fixture.backend.take_calls().last(),
        Some(&FakeCall::Wait {
            call_id: fixture.admitted.call_id,
            until,
            recheck_at: Some(recheck_after(&fixture, until)),
        })
    );
}

#[tokio::test]
async fn a_wait_that_is_over_ends_the_call_no_responders_and_not_before() {
    let (fixture, backend_time) = patient(PATIENT).await;
    let until = wait_until(&fixture);
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    backend_time
        .advance(WAIT.saturating_sub(Duration::from_micros(1)))
        .unwrap();
    let before = dispatcher(&fixture, first())
        .wait_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the wait is rescheduled");
    assert_eq!(before, Dispatched::Waiting { until });
    backend_time.advance(Duration::from_micros(1)).unwrap();
    fixture.backend.take_calls();

    let dispatched = dispatcher(&fixture, first())
        .wait_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the wait ends");

    assert_eq!(
        dispatched,
        Dispatched::Failed(PreClaimOutcome::NoResponders)
    );
    assert_eq!(
        fixture.backend.take_calls().last(),
        Some(&FakeCall::Resolve(Resolve {
            reason: ResolveReason::WaitExpired,
            target: ResolveTarget::Call(fixture.admitted.call_id),
            next: Next::Final,
        }))
    );
    assert_eq!(
        fixture
            .backend
            .outcome_of(&fixture.admitted.call_id)
            .map(|outcome| outcome.code),
        Some(i32::from(OutcomeCode::NoResponders))
    );
}

#[tokio::test]
async fn a_wait_entry_of_a_call_that_moved_on_is_acknowledged_and_changes_nothing() {
    let (fixture, _) = patient(PATIENT).await;
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 1, 4)]);
    let racer = dispatcher(&fixture, first());
    racer
        .wait_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the first racer dispatches");
    fixture.backend.take_calls();

    let second = racer
        .wait_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the second racer finds the call moved on");

    assert_eq!(second, Dispatched::Stale);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: fixture.admitted.call_id
            },
            FakeCall::AckExpired {
                kind: ExpiryKind::Wait,
                ids: vec![entry],
            },
        ],
        "the entry of a call that moved on is acknowledged and nothing else is asked"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
}

#[tokio::test]
async fn a_wait_entry_that_comes_due_at_the_deadline_is_left_to_the_deadline() {
    let (fixture, backend_time) = patient(PATIENT).await;
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    backend_time.set(fixture.admitted.deadline).unwrap();
    let claim = fixture.backend.claimed_by_a_reaper(
        ExpiryKind::Wait,
        &ExpirySubject::Call(fixture.admitted.call_id),
    );
    fixture.backend.take_calls();

    let dispatched = dispatcher(&fixture, first())
        .wait_due(&entry, &claim, fixture.admitted.call_id)
        .await
        .expect("the deadline decides");

    assert_eq!(dispatched, Dispatched::Stale);
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Waiting)
    );
    assert_eq!(
        fixture.backend.take_calls().last(),
        Some(&FakeCall::AckExpired {
            kind: ExpiryKind::Wait,
            ids: vec![entry],
        })
    );
    assert_eq!(wait_entry(&fixture), None);
}

#[tokio::test]
async fn a_wait_entry_that_comes_due_at_the_deadline_is_left_to_the_deadline_whether_or_not_a_group_has_come()
 {
    let (fixture, backend_time) = patient(PATIENT).await;
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    registered_group(&fixture);
    backend_time.set(fixture.admitted.deadline).unwrap();
    fixture.backend.take_calls();

    let dispatched = dispatcher(&fixture, first())
        .wait_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the deadline decides");

    assert_eq!(dispatched, Dispatched::Stale);
    assert_eq!(
        fixture.backend.take_calls(),
        vec![
            FakeCall::Call {
                call_id: fixture.admitted.call_id
            },
            FakeCall::Now,
            FakeCall::AckExpired {
                kind: ExpiryKind::Wait,
                ids: vec![entry],
            },
        ],
        "nothing is dispatched or resolved at the deadline"
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Waiting)
    );
}

#[tokio::test]
async fn a_registration_for_an_op_dispatches_the_calls_waiting_for_it() {
    let (fixture, _) = patient(PATIENT).await;
    waiting(&fixture).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 1, 4)]);

    let dispatched = dispatcher(&fixture, first())
        .dispatch_waiting(&fixture.admitted.op)
        .await
        .expect("the waiting calls are dispatched");

    assert_eq!(dispatched, vec![queued_in_eu(&fixture)]);
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
}

#[tokio::test]
async fn a_registration_for_an_op_does_not_dispatch_a_waiting_call_at_its_deadline() {
    let (fixture, backend_time) = patient(PATIENT).await;
    waiting(&fixture).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 1, 4)]);
    backend_time.set(fixture.admitted.deadline).unwrap();

    let dispatched = dispatcher(&fixture, first())
        .dispatch_waiting(&fixture.admitted.op)
        .await
        .expect("the waiting calls are read");

    assert_eq!(dispatched, vec![Dispatched::Stale]);
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Waiting)
    );
}

#[tokio::test]
async fn a_registration_for_an_op_with_no_waiting_call_dispatches_nothing() {
    let (fixture, _) = patient(PATIENT).await;
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 1, 4)]);

    let dispatched = dispatcher(&fixture, first())
        .dispatch_waiting(&fixture.admitted.op)
        .await
        .expect("nothing waits");

    assert_eq!(dispatched, Vec::new());
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Admitted)
    );
}

/// Another call like the fixture's, admitted and waiting for a responder until the same instant.
async fn another_waiting_call(fixture: &Fixture) -> CallId {
    let mut call = fixture
        .backend
        .admitted_call(&fixture.admitted.call_id)
        .expect("the fixture's call was admitted");
    call.call_id = CallId::generate();
    call.record.call_id = call.call_id.to_string();
    fixture
        .backend
        .admit(call.clone())
        .await
        .expect("the copy is admitted");
    fixture
        .backend
        .wait_one(&call.call_id, wait_until(fixture), None)
        .await
        .expect("the copy waits");
    call.call_id
}

fn registered_group(fixture: &Fixture) {
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 1, 4)]);
}

fn dispatch_calls(fixture: &Fixture) -> usize {
    fixture
        .backend
        .take_calls()
        .iter()
        .filter(|call| matches!(call, FakeCall::Dispatch { .. }))
        .count()
}

#[tokio::test]
async fn a_waiting_call_the_wake_cannot_dispatch_does_not_stop_the_calls_after_it() {
    let (fixture, _) = patient(PATIENT).await;
    waiting(&fixture).await;
    let mut ids = vec![fixture.admitted.call_id];
    for _ in 0..2 {
        ids.push(another_waiting_call(&fixture).await);
    }
    ids.sort_by_key(ToString::to_string);
    let mut unreadable = fixture
        .backend
        .call(&ids[0])
        .await
        .expect("the record is read")
        .expect("the call exists");
    unreadable
        .init
        .policy
        .as_mut()
        .expect("the call has a policy")
        .dispatch = Dispatch::Unspecified.into();
    fixture.backend.set_record(ids[0], unreadable);
    registered_group(&fixture);

    let dispatched = dispatcher(&fixture, first())
        .dispatch_waiting(&fixture.admitted.op)
        .await
        .expect("the wake goes on past the call it cannot dispatch");

    assert_eq!(dispatched.len(), 2, "{dispatched:?}");
    assert_eq!(
        ids.iter()
            .map(|call_id| fixture.backend.state_of(call_id))
            .collect::<Vec<_>>(),
        vec![
            Some(CallState::Waiting),
            Some(CallState::Queued),
            Some(CallState::Queued)
        ]
    );
}

#[tokio::test]
async fn the_wake_reads_every_page_of_the_calls_waiting_for_an_op() {
    let (fixture, _) = patient(PATIENT).await;
    waiting(&fixture).await;
    let mut ids = vec![fixture.admitted.call_id];
    for _ in 0..101 {
        ids.push(another_waiting_call(&fixture).await);
    }
    registered_group(&fixture);

    let dispatched = dispatcher(&fixture, first())
        .dispatch_waiting(&fixture.admitted.op)
        .await
        .expect("the waiting calls are dispatched");

    assert_eq!(dispatched.len(), 102, "a hundred and two calls, two pages");
    assert!(
        ids.iter()
            .all(|call_id| fixture.backend.state_of(call_id) == Some(CallState::Queued))
    );
}

#[tokio::test]
async fn a_call_listed_as_waiting_that_is_in_backoff_by_the_time_it_is_read_is_left_alone() {
    let (fixture, _) = patient(PATIENT).await;
    waiting(&fixture).await;
    let mut backing_off = fixture
        .backend
        .call(&fixture.admitted.call_id)
        .await
        .expect("the record is read")
        .expect("the call exists");
    backing_off.state = CallState::Backoff;
    fixture
        .backend
        .set_record(fixture.admitted.call_id, backing_off);
    registered_group(&fixture);
    fixture.backend.take_calls();

    let dispatched = dispatcher(&fixture, first())
        .dispatch_waiting(&fixture.admitted.op)
        .await
        .expect("the wake finds nothing to dispatch");

    assert_eq!(dispatched, Vec::new());
    assert_eq!(dispatch_calls(&fixture), 0);
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Waiting)
    );
}

#[tokio::test]
async fn a_listed_call_whose_record_is_gone_is_skipped_and_the_calls_after_it_are_dispatched() {
    let (fixture, _) = patient(PATIENT).await;
    waiting(&fixture).await;
    let mut ids = vec![fixture.admitted.call_id];
    ids.push(another_waiting_call(&fixture).await);
    ids.sort_by_key(ToString::to_string);
    fixture.backend.lose_record(ids[0]);
    registered_group(&fixture);

    let dispatched = dispatcher(&fixture, first())
        .dispatch_waiting(&fixture.admitted.op)
        .await
        .expect("the wake goes on");

    assert_eq!(dispatched.len(), 1, "{dispatched:?}");
    assert_eq!(fixture.backend.state_of(&ids[1]), Some(CallState::Queued));
}

#[tokio::test]
async fn two_parties_that_read_a_waiting_call_before_either_dispatched_it_queue_one_invocation() {
    let (fixture, _) = patient(PATIENT).await;
    waiting(&fixture).await;
    registered_group(&fixture);
    let read_before = DispatchableCall::of_record(
        fixture.admitted.call_id,
        &fixture
            .backend
            .call(&fixture.admitted.call_id)
            .await
            .expect("the record is read")
            .expect("the call exists"),
    )
    .expect("the call is dispatchable");

    let first_party = dispatcher(&fixture, first())
        .dispatch(&read_before)
        .await
        .expect("the first party dispatches");
    let second_party = dispatcher(&fixture, first())
        .dispatch(&read_before)
        .await
        .expect("the second party finds the call moved on");

    assert_eq!(first_party, queued_in_eu(&fixture));
    assert_eq!(second_party, Dispatched::Stale);
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
}

#[tokio::test]
async fn a_registration_and_the_wait_reaper_dispatch_a_waiting_call_once_whichever_comes_first() {
    for the_wake_first in [true, false] {
        let (fixture, _) = patient(PATIENT).await;
        waiting(&fixture).await;
        let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
        registered_group(&fixture);
        fixture.backend.take_calls();
        let dispatcher = dispatcher(&fixture, first());

        let (woken, reaped) = if the_wake_first {
            let woken = dispatcher.dispatch_waiting(&fixture.admitted.op).await;
            let reaped = dispatcher
                .wait_due(
                    &entry,
                    &crate::test_backend::unclaimed(),
                    fixture.admitted.call_id,
                )
                .await;
            (
                woken.expect("the wake runs").len(),
                reaped.expect("the reaper runs"),
            )
        } else {
            let reaped = dispatcher
                .wait_due(
                    &entry,
                    &crate::test_backend::unclaimed(),
                    fixture.admitted.call_id,
                )
                .await;
            let woken = dispatcher.dispatch_waiting(&fixture.admitted.op).await;
            (
                woken.expect("the wake runs").len(),
                reaped.expect("the reaper runs"),
            )
        };

        let queued = usize::from(the_wake_first);
        assert_eq!(woken, queued, "the wake first: {the_wake_first}");
        assert_eq!(
            reaped,
            if the_wake_first {
                Dispatched::Stale
            } else {
                queued_in_eu(&fixture)
            },
            "the wake first: {the_wake_first}"
        );
        assert_eq!(
            dispatch_calls(&fixture),
            1,
            "the wake first: {the_wake_first}"
        );
        assert_eq!(
            fixture.backend.state_of(&fixture.admitted.call_id),
            Some(CallState::Queued)
        );
        assert_eq!(wait_entry(&fixture), None);
    }
}

/// Housekeeping whose claim grace is `grace`.
fn housekeeping_with_grace(grace: Duration) -> ostrel_config::HousekeepingConfig {
    ostrel_config::HousekeepingConfig {
        claim_grace: ostrel_config::ConfigDuration::from_secs(grace.as_secs()),
        ..housekeeping()
    }
}

#[tokio::test]
async fn a_call_that_waits_and_finds_the_groups_without_credits_is_queued_until_the_wait_ends_or_a_grace_from_now()
 {
    for (grace, queue_expires_at) in [
        (Duration::from_secs(1), None),
        (Duration::from_secs(8), Some(Duration::from_secs(8))),
    ] {
        let (fixture, _) = patient(PATIENT).await;
        fixture
            .backend
            .set_members(&fixture.admitted.op, vec![group("eu", 1, 0)]);
        let now = fixture.clock.backend_now().expect("the clock is in range");
        let expected = queue_expires_at.map_or_else(|| wait_until(&fixture), |by| after(now, by));

        let dispatched = Dispatcher::new(
            &fixture.backend,
            &fixture.clock,
            asking_node(),
            &housekeeping_with_grace(grace),
            first(),
        )
        .drawing_span_ids_by(crate::span_id_draw::SpanIdDraw { below: &|_bound| 0 })
        .dispatch(&dispatchable(&fixture))
        .await
        .expect("the call is dispatched");

        assert_eq!(
            dispatched,
            Dispatched::Queued {
                group: "eu".parse().expect("the group name is valid"),
                queue_expires_at: expected
            },
            "claim grace {grace:?}"
        );
        assert_eq!(
            fixture.backend.state_of(&fixture.admitted.call_id),
            Some(CallState::Queued)
        );
    }
}

#[tokio::test]
async fn a_waiting_call_whose_group_appears_without_credits_is_queued_by_the_wait_reaper() {
    let (fixture, _) = patient(PATIENT).await;
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 1, 0)]);

    let dispatched = dispatcher(&fixture, first())
        .wait_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the wait ends");

    assert_eq!(
        dispatched,
        Dispatched::Queued {
            group: "eu".parse().expect("the group name is valid"),
            queue_expires_at: wait_until(&fixture)
        }
    );
}

#[tokio::test]
async fn a_waiting_call_whose_wait_is_over_and_whose_group_has_no_credit_is_queued_for_the_claim_grace()
 {
    let (fixture, backend_time) = patient(PATIENT).await;
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    backend_time.advance(WAIT).unwrap();
    fixture.local.advance(WAIT).unwrap();
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 1, 0)]);
    let now = fixture.clock.backend_now().expect("the clock is in range");

    let dispatched = dispatcher(&fixture, first())
        .wait_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the wait ends");

    assert_eq!(
        dispatched,
        Dispatched::Queued {
            group: "eu".parse().expect("the group name is valid"),
            queue_expires_at: after(now, housekeeping().claim_grace.as_duration()),
        }
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Queued)
    );
}

/// The resolutions the core sent since the last read of the calls.
fn resolutions(fixture: &Fixture) -> Vec<Resolve> {
    fixture
        .backend
        .take_calls()
        .into_iter()
        .filter_map(|call| {
            if let FakeCall::Resolve(resolve) = call {
                Some(resolve)
            } else {
                None
            }
        })
        .collect()
}

#[tokio::test]
async fn an_at_most_once_wait_that_ends_ends_a_call_that_was_never_dispatched() {
    let (fixture, backend_time) = patient(PATIENT).await;
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    backend_time.advance(WAIT).unwrap();
    fixture.backend.take_calls();

    dispatcher(&fixture, first())
        .wait_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the wait ends");

    assert_eq!(
        resolutions(&fixture),
        vec![Resolve {
            reason: ResolveReason::WaitExpired,
            target: ResolveTarget::Call(fixture.admitted.call_id),
            next: Next::Final,
        }],
        "the Backend counts no attempt for a call that was never dispatched"
    );
}

#[tokio::test]
async fn an_at_least_once_wait_that_ends_ends_the_first_attempt_queued_for_any_group() {
    let (fixture, backend_time) = patient(PATIENT_DURABLE).await;
    waiting(&fixture).await;
    let attempt = AttemptRef {
        call_id: fixture.admitted.call_id,
        branch: Branch::Unicast,
        attempt: AttemptNumber::FIRST,
    };
    let (entry, _) = fixture
        .backend
        .expiry_entry(ExpiryKind::Queue, &ExpirySubject::Attempt(attempt.clone()))
        .expect("the queued invocation has a Queue entry");
    backend_time.advance(WAIT).unwrap();
    fixture.backend.take_calls();

    expire_unclaimed(
        &fixture.backend,
        &entry,
        &crate::test_backend::unclaimed(),
        &attempt,
        &BackoffDraw::UNIFORM,
        &crate::test_support::reselecting_the_first(),
        &RetryTimers::disconnected(),
    )
    .await
    .expect("the queue expiry ends the call");

    assert_eq!(
        resolutions(&fixture),
        vec![Resolve {
            reason: ResolveReason::QueueExpired {
                outcome: PreClaimOutcome::NoResponders.outcome(),
            },
            target: ResolveTarget::Attempt(attempt),
            next: Next::Final,
        }],
        "the Backend counts the attempt that was queued: one"
    );
}

fn queue_spec_of(fixture: &Fixture, calls: &[FakeCall]) -> DispatchSpec {
    calls
        .iter()
        .rev()
        .find_map(|call| {
            if let FakeCall::Dispatch { call_id, spec } = call
                && *call_id == fixture.admitted.call_id
            {
                Some(spec.clone())
            } else {
                None
            }
        })
        .expect("the call was queued")
}

#[tokio::test]
async fn an_at_least_once_targeted_call_with_no_usable_group_is_queued_for_the_group_it_is_pinned_to()
 {
    let (fixture, _) = patient(PATIENT_PINNED_DURABLE).await;
    let until = wait_until(&fixture);

    let dispatched = waiting(&fixture).await;

    assert_eq!(
        dispatched,
        Dispatched::QueuedUnassigned {
            queue_expires_at: until
        }
    );
    assert_eq!(
        queue_spec_of(&fixture, &fixture.backend.take_calls()).target,
        Target::Group {
            span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            branch: Branch::Unicast,
            group: "tenant-acme".parse().expect("the test group name is valid"),
        }
    );
}

#[tokio::test]
async fn an_at_least_once_preferred_call_with_no_usable_group_is_queued_for_its_preferred_groups_only()
 {
    let (fixture, _) = patient(PATIENT_ORDERED_DURABLE).await;

    waiting(&fixture).await;

    assert_eq!(
        queue_spec_of(&fixture, &fixture.backend.take_calls()).target,
        Target::Unassigned {
            span_id: ostrel_backend::types::SpanId::from_nonzero(std::num::NonZeroU64::MIN),
            allowed_groups: Some(vec![
                "eu".parse().expect("the group name is valid"),
                "us".parse().expect("the group name is valid"),
            ]),
        }
    );
}

#[tokio::test]
async fn a_wait_that_ends_under_a_policy_that_retries_no_responders_backs_off_for_the_retry() {
    let (fixture, backend_time) = patient(PATIENT_RETRYING).await;
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    backend_time.advance(WAIT).unwrap();
    let retry_at = after(
        Ts::try_from(fixture.backend.now_micros()).expect("the test instant is valid"),
        Duration::from_secs(1),
    );
    fixture.backend.take_calls();

    let dispatched = dispatcher(&fixture, first())
        .wait_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the wait ends");

    assert_eq!(
        dispatched,
        Dispatched::Retried(PreClaimOutcome::NoResponders)
    );
    assert_eq!(
        resolutions(&fixture),
        vec![Resolve {
            reason: ResolveReason::WaitExpired,
            target: ResolveTarget::Call(fixture.admitted.call_id),
            next: Next::RetryAt(retry_at),
        }]
    );
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Backoff)
    );
    assert_eq!(fixture.backend.outcome_of(&fixture.admitted.call_id), None);
}

#[tokio::test]
async fn a_wait_that_ends_under_a_policy_with_one_attempt_ends_the_call_no_responders() {
    let (fixture, backend_time) = patient(PATIENT_SINGLE_ATTEMPT).await;
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    backend_time.advance(WAIT).unwrap();
    fixture.backend.take_calls();

    let dispatched = dispatcher(&fixture, first())
        .wait_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the wait ends");

    assert_eq!(
        dispatched,
        Dispatched::Failed(PreClaimOutcome::NoResponders)
    );
    assert_eq!(
        resolutions(&fixture),
        vec![Resolve {
            reason: ResolveReason::WaitExpired,
            target: ResolveTarget::Call(fixture.admitted.call_id),
            next: Next::Final,
        }]
    );
}

#[tokio::test]
async fn a_node_clock_ahead_of_the_backend_does_not_end_the_wait_of_a_call_it_wakes() {
    let local = local_clock();
    let backend_time = backend_clock();
    let fixture = fixture_with_clocks(PATIENT, Arc::clone(&local), Arc::clone(&backend_time)).await;
    let until = wait_until(&fixture);
    waiting(&fixture).await;
    local.advance(WAIT + Duration::from_secs(1)).unwrap();
    fixture.backend.take_calls();

    let woken = dispatcher(&fixture, first())
        .dispatch_waiting(&fixture.admitted.op)
        .await
        .expect("the wake goes on");

    assert_eq!(woken, vec![Dispatched::Waiting { until }]);
    assert_eq!(resolutions(&fixture), Vec::<Resolve>::new());
    assert_eq!(
        fixture.backend.state_of(&fixture.admitted.call_id),
        Some(CallState::Waiting)
    );
}

#[tokio::test]
async fn a_wake_that_finds_no_usable_group_after_the_wait_ended_by_the_nodes_reading_leaves_the_end_to_the_wait_entry()
 {
    let local = local_clock();
    let backend_time = backend_clock();
    let fixture = fixture_with_clocks(PATIENT, Arc::clone(&local), Arc::clone(&backend_time)).await;
    let until = wait_until(&fixture);
    waiting(&fixture).await;
    backend_time.advance(WAIT).unwrap();
    local.advance(WAIT).unwrap();
    fixture.backend.take_calls();

    let woken = dispatcher(&fixture, first())
        .dispatch_waiting(&fixture.admitted.op)
        .await
        .expect("the wake goes on");

    assert_eq!(woken, vec![Dispatched::Waiting { until }]);
    assert_eq!(resolutions(&fixture), Vec::<Resolve>::new());
    assert!(wait_entry(&fixture).is_some(), "the entry ends the wait");
}

#[tokio::test]
async fn one_wake_of_an_op_reads_ten_pages_and_leaves_the_rest_to_the_wait_reaper() {
    let (fixture, _) = patient(PATIENT).await;
    waiting(&fixture).await;
    let mut ids = vec![fixture.admitted.call_id];
    for _ in 0..1_004 {
        ids.push(another_waiting_call(&fixture).await);
    }
    registered_group(&fixture);

    let dispatched = dispatcher(&fixture, first())
        .dispatch_waiting(&fixture.admitted.op)
        .await
        .expect("the waiting calls of ten pages are dispatched");

    assert_eq!(dispatched.len(), 1_000, "ten pages of a hundred calls");
    let still_waiting = ids
        .iter()
        .filter(|call_id| fixture.backend.state_of(call_id) == Some(CallState::Waiting))
        .count();
    assert_eq!(still_waiting, 5, "the calls after the tenth page wait on");
}

mod arming {
    use super::*;
    use crate::dispatch::retry_timers::{ArmedRetry, retry_timers};

    #[tokio::test]
    async fn a_wait_that_ends_in_a_retry_arms_the_timer_of_its_retry() {
        let (fixture, backend_time) = patient(PATIENT_RETRYING).await;
        waiting(&fixture).await;
        let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
        backend_time.advance(WAIT).unwrap();
        let retry_at = after(
            Ts::try_from(fixture.backend.now_micros()).expect("the test instant is valid"),
            Duration::from_secs(1),
        );
        let (retries, mut queue) = retry_timers();

        let dispatched = dispatcher(&fixture, first())
            .arming_retries_on(retries)
            .wait_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.admitted.call_id,
            )
            .await
            .expect("the wait ends");

        assert_eq!(
            dispatched,
            Dispatched::Retried(PreClaimOutcome::NoResponders)
        );
        let trace = crate::test_support::trace_of_the_sample_call(
            &fixture.backend,
            fixture.admitted.call_id,
        )
        .await;
        assert_eq!(
            queue.armed_so_far(),
            vec![ArmedRetry {
                call_id: fixture.admitted.call_id,
                branch: Branch::Unicast,
                attempt: AttemptNumber::try_from(2)
                    .expect("the retry of the first attempt is the second"),
                at: retry_at,
                trace: Some(trace),
            }]
        );
    }

    #[tokio::test]
    async fn a_wait_that_ends_the_call_arms_nothing() {
        let (fixture, backend_time) = patient(PATIENT_SINGLE_ATTEMPT).await;
        waiting(&fixture).await;
        let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
        backend_time.advance(WAIT).unwrap();
        let (retries, mut queue) = retry_timers();

        dispatcher(&fixture, first())
            .arming_retries_on(retries)
            .wait_due(
                &entry,
                &crate::test_backend::unclaimed(),
                fixture.admitted.call_id,
            )
            .await
            .expect("the wait ends");

        assert_eq!(queue.armed_so_far(), Vec::new());
    }
}

#[tokio::test]
async fn a_call_that_prefers_labels_is_queued_for_any_group_with_its_preference() {
    let (mut fixture, _) = patient(PATIENT_DURABLE).await;
    let preference = ostrel_backend::types::InstancePreference {
        labels: std::collections::BTreeMap::from([("zone".to_owned(), "b".to_owned())]),
        wait: Duration::from_secs(3),
    };
    fixture.admitted.prefer = Some(preference.clone());

    let dispatched = waiting(&fixture).await;

    assert!(matches!(dispatched, Dispatched::QueuedUnassigned { .. }));
    assert_eq!(
        fixture.backend.queue_preference(&fixture.admitted.call_id),
        Some(preference)
    );
}

/// A waiting call is never claimed in the combined step, which claims only an admitted call: a seat of the node
/// would only lend its credit to a step bound to degrade, and its Session would be woken for nothing.
#[tokio::test]
async fn a_waiting_call_takes_no_combined_step_though_a_seat_of_the_node_serves_its_group() {
    use crate::local_seats::{LocalSeats, SeatTerms, UnpromisedCredits};
    use ostrel_backend::types::SessionId;
    use ostrel_gateway_proto::identifiers::RegId;

    let (fixture, _) = patient(PATIENT).await;
    waiting(&fixture).await;
    let (entry, _) = wait_entry(&fixture).expect("a waiting call has a Wait entry");
    fixture
        .backend
        .set_members(&fixture.admitted.op, vec![group("eu", 1, 4)]);
    let seats = LocalSeats::new();
    let credits = UnpromisedCredits::granted(1);
    let (sender, mut deliveries) = tokio::sync::mpsc::channel(4);
    let _enrolment = seats.enrol(
        SeatTerms {
            reg_id: RegId::generate(),
            session_id: SessionId::try_from("session-here").expect("the session id is not empty"),
            group: "eu".parse().expect("the group name is valid"),
            ops: vec![PATIENT.parse().expect("the op is valid")],
            credits: Arc::clone(&credits),
        },
        sender,
    );
    fixture.backend.take_calls();

    let dispatched = dispatcher(&fixture, first())
        .dispatching_locally(&seats, Duration::from_secs(30))
        .wait_due(
            &entry,
            &crate::test_backend::unclaimed(),
            fixture.admitted.call_id,
        )
        .await
        .expect("the waiting call is dispatched");

    assert_eq!(dispatched, queued_in_eu(&fixture));
    assert!(
        !fixture
            .backend
            .take_calls()
            .iter()
            .any(|call| matches!(call, FakeCall::DispatchAndClaim { .. })),
        "no combined step was sent"
    );
    assert_eq!(credits.get(), 1);
    assert!(deliveries.try_recv().is_err());
}
